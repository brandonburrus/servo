//! The widgets of the sessions that this process has, and what each of them is told.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    Error, GitHubReader, Result, ServiceHandle, SessionHandle, SessionId, ShownWidget,
    SlashCommandEntry, Warning, WidgetAnswer, WidgetHost, WidgetPage, WidgetRun, WidgetTab,
    Widgets,
};
use tokio::sync::{Notify, mpsc, oneshot, watch};

use crate::ID;
use crate::facts;
use crate::manifest::{Manifest, Reads};
use crate::project::{self, Project};
use crate::rows::{Answer, Shows};
use crate::run::{self, ANSWER, Ended, GAP, Known, Say, Seen, Start};
use crate::source;
use crate::store::{Kept, LINES_MOST, On, Store};

/// Widgets start this long after somebody first looks, so that they hold up nothing.
const FIRST: Duration = Duration::from_millis(300);
/// How long after nobody looks any more they end.
const UNSEEN: Duration = Duration::from_secs(3);
/// How often it is looked at which ones are on, and whether their files are the same.
const SYNC: Duration = Duration::from_secs(2);
const MEMORY: Duration = Duration::from_secs(5);
const MEMORY_MOST: u64 = 256 * 1024 * 1024;
/// How often GitHub is asked, and how often while checks run.
const PULL: Duration = Duration::from_secs(60);
const PULL_RUNS: Duration = Duration::from_secs(30);
const COSTS: Duration = Duration::from_secs(60);
/// How often the files that git ignores are looked for while a turn runs.
const CLOSED: Duration = Duration::from_secs(10);
/// The shortest time between two reports of what the session used.
const USAGE: Duration = Duration::from_secs(2);
/// How often a widget can fail before it stays off.
const FAILS: u32 = 3;
/// How long it waits after it failed, times how often it has.
const AGAIN: Duration = Duration::from_secs(1);
/// How many things wait to be said to one widget.
const SAYS: usize = 64;

pub(crate) struct Hub {
    pub(crate) host: Arc<dyn WidgetHost>,
    pub(crate) store: OnceLock<Store>,
    github: Mutex<ServiceHandle<dyn GitHubReader>>,
    rooms: Mutex<HashMap<SessionId, Arc<Room>>>,
    commands: Mutex<Option<Vec<source::Entry>>>,
    /// Whether the model has the command in a session of this process.
    pub(crate) offered: AtomicBool,
    holds: tokio::sync::OnceCell<std::result::Result<(), String>>,
}

/// What a session has of its own.
#[derive(Default)]
pub(crate) struct Room {
    seen: Mutex<Option<Instant>>,
    is_attended: AtomicBool,
    live: Mutex<Vec<Live>>,
    failed: Mutex<HashMap<String, Failed>>,
    known: Known,
    /// Something happened that is looked at right away.
    poke: Notify,
    turn_over: AtomicBool,
    pub(crate) used: AtomicBool,
    pub(crate) turn_runs: AtomicBool,
    pub(crate) turn_began: Mutex<Option<Instant>>,
    /// The commands that run, by the id of the call.
    pub(crate) calls: Mutex<HashMap<String, String>>,
    /// The owner asked for a widget with `/widgets new`.
    pub(crate) wished: AtomicBool,
    is_over: AtomicBool,
}

/// How often a widget failed with the same files, and why the last time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Failed {
    digest: String,
    pub(crate) times: u32,
    pub(crate) why: String,
}

impl Failed {
    pub(crate) fn is_off(&self) -> bool {
        self.times >= FAILS
    }
}

/// A widget that runs in a session, or is about to again.
struct Live {
    on: On,
    reads: Vec<Reads>,
    project: Option<Project>,
    says: mpsc::Sender<Say>,
    seen: Arc<Seen>,
    stop: watch::Sender<bool>,
}

/// What a widget gets of its `reads`.
pub(crate) fn granted(manifest: &Manifest, without_messages: bool) -> Vec<Reads> {
    let reads = manifest.reads.iter().copied();
    reads
        .filter(|reads| !(without_messages && reads.is_private()))
        .collect()
}

pub(crate) fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Do `work`, which waits for the disk or a program, where that holds up nothing.
pub(crate) async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> std::result::Result<T, String> + Send + 'static,
) -> std::result::Result<T, String> {
    let done = tokio::task::spawn_blocking(work).await;
    done.unwrap_or_else(|error| Err(format!("it stopped: {error}")))
}

impl Hub {
    pub(crate) fn new(host: Arc<dyn WidgetHost>) -> Self {
        Self {
            host,
            store: OnceLock::new(),
            github: Mutex::default(),
            rooms: Mutex::default(),
            commands: Mutex::default(),
            offered: AtomicBool::new(false),
            holds: tokio::sync::OnceCell::new(),
        }
    }

    /// Begin anew, as `/reload` does: what failed is tried again.
    pub(crate) fn set_up(&self, github: ServiceHandle<dyn GitHubReader>) {
        *lock(&self.github) = github;
        *lock(&self.commands) = None;
        for room in lock(&self.rooms).values() {
            lock(&room.failed).clear();
            room.poke.notify_one();
        }
    }

    pub(crate) fn store(&self) -> std::result::Result<Store, String> {
        if let Some(store) = self.store.get() {
            return Ok(store.clone());
        }
        let home = self.host.servo_home();
        let home = home.map_err(|error| error.message().to_owned())?;
        Ok(self.store.get_or_init(|| Store::new(home)).clone())
    }

    /// Whether a widget can run here at all.
    pub(crate) async fn holds(&self) -> std::result::Result<(), String> {
        let ask = || async {
            let holds = self.host.holds().await;
            holds.map_err(|error| error.message().to_owned())
        };
        self.holds.get_or_init(ask).await.clone()
    }

    pub(crate) fn room(&self, session: &SessionId) -> Arc<Room> {
        Arc::clone(lock(&self.rooms).entry(session.clone()).or_default())
    }

    /// The session is over.
    pub(crate) fn forget(&self, session: &SessionId) {
        if let Some(room) = lock(&self.rooms).remove(session) {
            room.is_over.store(true, Ordering::SeqCst);
            room.poke.notify_one();
        }
    }

    /// Why a widget that is on does not run in `session`, by its name.
    pub(crate) fn failed(&self, session: &SessionId) -> HashMap<String, Failed> {
        lock(&self.room(session).failed).clone()
    }

    /// Look at once at which widgets are on.
    pub(crate) fn look_again(&self) {
        for room in lock(&self.rooms).values() {
            room.poke.notify_one();
        }
    }

    /// The slash commands of the widgets that are on. The same ones are the same objects.
    pub(crate) fn commands(self: &Arc<Self>) -> Vec<Arc<SlashCommandEntry>> {
        if let Some(commands) = &*lock(&self.commands) {
            return commands
                .iter()
                .map(|(_, entry)| Arc::clone(entry))
                .collect();
        }
        let on = self.store().and_then(|store| store.on());
        self.set_commands(&on.unwrap_or_default())
    }

    fn set_commands(self: &Arc<Self>, on: &[On]) -> Vec<Arc<SlashCommandEntry>> {
        let mut held = lock(&self.commands);
        let entries = source::entries(self, on, held.as_deref().unwrap_or_default());
        let commands = entries.iter().map(|(_, entry)| Arc::clone(entry)).collect();
        *held = Some(entries);
        commands
    }

    /// Ask `widget` in `session`, and wait for its answer.
    pub(crate) async fn ask(
        &self,
        session: &SessionId,
        widget: &str,
        method: &'static str,
        params: Value,
    ) -> std::result::Result<Answer, String> {
        let room = self.room(session);
        let says = {
            let live = lock(&room.live);
            let live = live.iter().find(|live| live.on.kept.name == widget);
            // One that just went off stays listed for a moment, and nothing listens to it.
            live.map(|live| live.says.clone())
                .filter(|says| !says.is_closed())
        };
        let Some(says) = says else {
            return Err(match lock(&room.failed).get(widget) {
                Some(failed) if failed.is_off() => {
                    format!("{widget} is off until /reload: it {}", failed.why)
                }
                _ => format!("{widget} is not running yet; try it again"),
            });
        };
        let (answer, answered) = oneshot::channel();
        let ask = Say::Ask {
            method,
            params,
            answer,
        };
        let busy = || format!("{widget} is busy; try it again");
        says.try_send(ask).map_err(|_| busy())?;
        // One that starts has its own time for that.
        match tokio::time::timeout(ANSWER * 6, answered).await {
            Ok(Ok(answer)) => answer.map_err(|why| format!("{widget}: {why}")),
            Ok(Err(_)) => Err(format!("{widget} did not answer")),
            Err(_) => Err(busy()),
        }
    }

    /// The page of `widget` in `session`, when it is on and has one.
    fn page(&self, session: &SessionId, widget: &str) -> Option<WidgetPage> {
        let room = self.room(session);
        let live = lock(&room.live);
        let live = live.iter().find(|live| live.on.kept.name == widget)?;
        live.on.manifest.page.as_ref()?;
        Some(live.seen.shows().page.into())
    }

    /// What `widget` shows in `session` now.
    pub(crate) fn shows(&self, session: &SessionId, widget: &str) -> Option<Shows> {
        let room = self.room(session);
        let live = lock(&room.live);
        let live = live.iter().find(|live| live.on.kept.name == widget)?;
        Some(live.seen.shows())
    }
}

#[async_trait]
impl Widgets for Shown {
    fn shown(&self, session: &Arc<dyn SessionHandle>) -> Vec<ShownWidget> {
        if session.depth() > 0 || session.automation().is_some() {
            return Vec::new();
        }
        let room = self.0.room(&session.id());
        *lock(&room.seen) = Some(Instant::now());
        if !room.is_attended.swap(true, Ordering::SeqCst) {
            tokio::spawn(attend(
                Arc::clone(&self.0),
                Arc::clone(&room),
                Arc::clone(session),
            ));
        }
        let live = lock(&room.live);
        let mut lines = 0;
        live.iter()
            .map(|live| {
                let shows = live.seen.shows();
                let mut shown = ShownWidget::new(&live.on.kept.name, live.on.kept.place);
                if live.on.manifest.line.is_some() && !shows.line.is_empty() && lines < LINES_MOST {
                    lines += 1;
                    shown = shown.with_line(shows.line);
                }
                if live.on.manifest.entry {
                    shown = shown.with_entry(shows.entry);
                }
                let manifest = &live.on.manifest;
                let page = manifest.page.as_ref().zip(manifest.command.as_ref());
                shown.with_page(page.map(|(title, command)| {
                    WidgetTab::new(title, &command.name, live.seen.page.load(Ordering::Relaxed))
                }))
            })
            .filter(|it| !it.line.is_empty() || !it.entry.is_empty() || it.page.is_some())
            .collect()
    }

    async fn press(
        &self,
        session: Arc<dyn SessionHandle>,
        widget: &str,
        id: &str,
    ) -> Result<WidgetAnswer> {
        let of = session.id();
        let asked = self.0.ask(&of, widget, "press", json!({"id": id}));
        let answer = asked.await.map_err(Error::Other)?;
        let clean = |text: Option<String>| text.map(|text| session.redact_text(&text));
        Ok(WidgetAnswer::default()
            .with_text(clean(answer.text))
            .with_fill(clean(answer.fill)))
    }

    fn page(&self, session: &dyn SessionHandle, widget: &str) -> Result<WidgetPage> {
        let mut page = self
            .0
            .page(&session.id(), widget)
            .ok_or_else(|| Error::Invalid(format!("{widget} has no page here")))?;
        for text in page.texts_mut() {
            *text = session.redact_text(text);
        }
        Ok(page)
    }
}

/// What the host asks for the widgets of a session.
pub(crate) struct Shown(pub(crate) Arc<Hub>);

impl Room {
    /// Whether somebody looks at the session now, on a screen that draws widgets.
    pub(crate) fn is_seen(&self) -> bool {
        lock(&self.seen).is_some_and(|seen| seen.elapsed() < UNSEEN)
    }

    pub(crate) fn turn_ended(&self) {
        self.turn_runs.store(false, Ordering::SeqCst);
        self.turn_over.store(true, Ordering::SeqCst);
        self.poke.notify_one();
    }

    pub(crate) fn used_more(&self) {
        self.used.store(true, Ordering::SeqCst);
        self.poke.notify_one();
    }

    /// Whether a widget here is told `method`.
    pub(crate) fn wants(&self, method: &str) -> bool {
        lock(&self.live)
            .iter()
            .any(|live| run::wants(&live.reads, method))
    }

    /// Tell every widget that wants to know. `output` is what goes only to those that may
    /// read what commands print.
    pub(crate) fn tell(&self, method: &'static str, params: &Value, output: Option<&Value>) {
        for live in lock(&self.live).iter() {
            if !run::wants(&live.reads, method) {
                continue;
            }
            let mut params = params.clone();
            if let (Some(Value::Object(output)), Value::Object(params)) = (output, &mut params)
                && live.reads.contains(&Reads::Output)
            {
                params.extend(output.clone());
            }
            let _ = live.says.try_send(Say::Event { method, params });
        }
    }

    /// Tell what is true until the next time, also to those that start later.
    pub(crate) fn tell_known(&self, method: &'static str, params: Value) {
        let was = lock(&self.known).insert(method, params.clone());
        if was.as_ref() != Some(&params) {
            self.tell(method, &params, None);
        }
    }

    pub(crate) fn no_longer(&self, method: &'static str) {
        lock(&self.known).remove(method);
    }
}

/// Look after the widgets of `session` for as long as somebody looks at it.
async fn attend(hub: Arc<Hub>, room: Arc<Room>, session: Arc<dyn SessionHandle>) {
    tokio::time::sleep(FIRST).await;
    let mut due = Due::default();
    loop {
        if room.is_over.load(Ordering::SeqCst) || !room.is_seen() {
            for live in lock(&room.live).drain(..) {
                live.stop.send_replace(true);
            }
            room.is_attended.store(false, Ordering::SeqCst);
            // Somebody can have looked again just before that was said.
            let back = !room.is_over.load(Ordering::SeqCst) && room.is_seen();
            if !back || room.is_attended.swap(true, Ordering::SeqCst) {
                return;
            }
        }
        if hub.holds().await.is_ok() {
            due.look(&hub, &room, &session).await;
        }
        tokio::select! {
            () = tokio::time::sleep(SYNC) => {}
            () = room.poke.notified() => {}
        }
    }
}

/// When each thing was last looked at.
#[derive(Default)]
struct Due {
    memory: Option<Instant>,
    pull: Option<Instant>,
    runs_checks: bool,
    costs: Option<Instant>,
    closed: Option<Instant>,
    usage: Option<Instant>,
    project: Option<std::result::Result<Option<Project>, String>>,
}

/// Whether `last` is longer ago than `every`, and if so that it is now.
fn is_due(last: &mut Option<Instant>, every: Duration) -> bool {
    let due = last.is_none_or(|last| last.elapsed() >= every);
    if due {
        *last = Some(Instant::now());
    }
    due
}

impl Due {
    async fn look(&mut self, hub: &Arc<Hub>, room: &Arc<Room>, session: &Arc<dyn SessionHandle>) {
        let Ok(store) = hub.store() else { return };
        let on = {
            let store = store.clone();
            apart(move || store.on()).await
        };
        // What runs goes on while that cannot be read.
        let Ok(on) = on else { return };
        hub.set_commands(&on);
        let turn_over = room.turn_over.swap(false, Ordering::SeqCst);
        let wants_project = |on: &On| on.manifest.reads.contains(&Reads::Project);
        if on.iter().any(wants_project) {
            let runs = room.turn_runs.load(Ordering::SeqCst);
            if self.project.is_none() || turn_over || (runs && is_due(&mut self.closed, CLOSED)) {
                self.project = Some(read_project(&store, session).await);
            }
        }
        self.sync(hub, room, session, &store, on);
        self.tell(hub, room, session, turn_over).await;
        if is_due(&mut self.memory, MEMORY) {
            let seen: Vec<Arc<Seen>> = lock(&room.live)
                .iter()
                .map(|live| Arc::clone(&live.seen))
                .collect();
            let pid = |seen: &Arc<Seen>| seen.pid.load(Ordering::Relaxed);
            let pids: Vec<u32> = seen.iter().map(pid).filter(|pid| *pid != 0).collect();
            if !pids.is_empty() {
                let takes = hub.host.memory(&pids).await;
                for (at, _) in takes.iter().filter(|(_, bytes)| *bytes > MEMORY_MOST) {
                    if let Some(seen) = seen.iter().find(|seen| pid(seen) == *at) {
                        seen.too_big.notify_one();
                    }
                }
            }
        }
    }

    /// Have those run that are `on`, and no others.
    fn sync(
        &self,
        hub: &Arc<Hub>,
        room: &Arc<Room>,
        session: &Arc<dyn SessionHandle>,
        store: &Store,
        on: Vec<On>,
    ) {
        let mut live = lock(&room.live);
        let mut before: Vec<Live> = live.drain(..).collect();
        for on in on {
            let reads = granted(&on.manifest, on.kept.without_messages);
            let project = match (&self.project, reads.contains(&Reads::Project)) {
                (Some(Ok(project)), true) => project.clone(),
                _ => None,
            };
            let is_same = |live: &Live| {
                let place = on.kept.place;
                let kept = Kept {
                    place,
                    ..live.on.kept.clone()
                };
                kept == on.kept && live.project == project && !live.says.is_closed()
            };
            if let Some(at) = before.iter().position(is_same) {
                let mut same = before.swap_remove(at);
                same.on.kept.place = on.kept.place;
                live.push(same);
                continue;
            }
            let failed = lock(&room.failed).get(&on.kept.name).cloned();
            if failed.is_some_and(|failed| failed.is_off() && failed.digest == on.kept.digest) {
                continue;
            }
            let (says, said) = mpsc::channel(SAYS);
            let (stop, stopped) = watch::channel(false);
            let seen = Arc::new(Seen::default());
            // Its rows stay while it starts again.
            let was = before.iter().find(|live| live.on.kept.name == on.kept.name);
            if let Some(was) = was.filter(|was| was.on.kept.digest == on.kept.digest) {
                *lock(&seen.shows) = was.seen.shows();
                let page = was.seen.page.load(Ordering::Relaxed);
                seen.page.store(page, Ordering::Relaxed);
            }
            let name = &on.kept.name;
            let cwd = session.cwd().unwrap_or_default();
            let run = widget_run(
                &on.manifest,
                &store.whole(name),
                &store.approved(name, &on.kept.digest),
                &store.writable(name),
                &cwd,
            )
            .with_sites(on.manifest.sites.clone())
            .with_project(project.as_ref().map(|project| project.root.clone()))
            .with_closed(project.clone().map_or_else(Vec::new, |it| it.closed));
            let keeps = Keeps {
                hub: Arc::clone(hub),
                room: Arc::clone(room),
                session: Arc::clone(session),
                on: on.clone(),
                reads: reads.clone(),
                seen: Arc::clone(&seen),
                run,
                guard: store.whole(name).join(format!("process-{}", session.id())),
            };
            tokio::spawn(keeps.go(said, stopped));
            live.push(Live {
                on,
                reads,
                project,
                says,
                seen,
                stop,
            });
        }
        for gone in before {
            gone.stop.send_replace(true);
        }
    }

    /// Tell the widgets what is different by now.
    async fn tell(
        &mut self,
        hub: &Arc<Hub>,
        room: &Arc<Room>,
        session: &Arc<dyn SessionHandle>,
        turn_over: bool,
    ) {
        let clean = |value: Value| redacted(value, &|text| session.redact_text(text));
        if room.wants("files.changed")
            && (turn_over || self.usage.is_none())
            && let Some(files) = facts::files(session).await
        {
            room.tell_known("files.changed", clean(files));
        }
        let used = room.used.load(Ordering::SeqCst);
        if room.wants("usage.changed")
            && (turn_over || self.usage.is_none() || used)
            && (turn_over || is_due(&mut self.usage, USAGE))
        {
            room.used.store(false, Ordering::SeqCst);
            room.tell_known("usage.changed", facts::usage(session).await);
        }
        self.usage.get_or_insert_with(Instant::now);
        let every = if self.runs_checks { PULL_RUNS } else { PULL };
        if room.wants("pull_request") && (turn_over || is_due(&mut self.pull, every)) {
            self.pull = Some(Instant::now());
            let reader = lock(&hub.github).get();
            let cwd = session.cwd();
            if let Some(pull) = facts::pull_request(reader, cwd).await {
                self.runs_checks = facts::runs_checks(&pull);
                room.tell_known("pull_request", clean(pull));
            }
        }
        if room.wants("costs") && (turn_over || is_due(&mut self.costs, COSTS)) {
            self.costs = Some(Instant::now());
            if let Ok(costs) = hub.host.costs().await {
                let costs = json!({
                    "today_usd": costs.today, "week_usd": costs.week, "month_usd": costs.month,
                });
                room.tell_known("costs", costs);
            }
        }
    }
}

pub(crate) async fn read_project(
    store: &Store,
    session: &Arc<dyn SessionHandle>,
) -> std::result::Result<Option<Project>, String> {
    let denied = session.read_denied().unwrap_or_default();
    project_of(store, session.cwd(), denied).await
}

pub(crate) async fn project_of(
    store: &Store,
    cwd: Option<std::path::PathBuf>,
    denied: Vec<std::path::PathBuf>,
) -> std::result::Result<Option<Project>, String> {
    let Some(cwd) = cwd else { return Ok(None) };
    let home = store.folder("");
    apart(move || {
        let home = home.parent().and_then(Path::parent).unwrap_or(&home);
        project::Project::of(&cwd, &denied, home)
    })
    .await
}

/// The run of a widget by its `widget.json`.
pub(crate) fn widget_run(
    manifest: &Manifest,
    whole: &Path,
    files: &Path,
    state: &Path,
    cwd: &Path,
) -> WidgetRun {
    let mut words = manifest.run.iter().cloned();
    let program = words.next().unwrap_or_default();
    WidgetRun::new(program, whole, files, state, cwd).with_args(words.collect())
}

/// Every text in `value` as `clean` leaves it.
pub(crate) fn redacted(value: Value, clean: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(text) => Value::String(clean(&text)),
        Value::Array(all) => all.into_iter().map(|it| redacted(it, clean)).collect(),
        Value::Object(all) => {
            let all = all.into_iter().map(|(key, it)| (key, redacted(it, clean)));
            Value::Object(all.collect())
        }
        other => other,
    }
}

/// Keeps one widget running, and starts it again after it failed.
struct Keeps {
    hub: Arc<Hub>,
    room: Arc<Room>,
    session: Arc<dyn SessionHandle>,
    on: On,
    reads: Vec<Reads>,
    seen: Arc<Seen>,
    run: WidgetRun,
    guard: std::path::PathBuf,
}

impl Keeps {
    async fn go(self, mut says: mpsc::Receiver<Say>, mut stop: watch::Receiver<bool>) {
        loop {
            let made = run::prepare(&self.run);
            let start = Start {
                host: &*self.hub.host,
                run: self.run.clone(),
                manifest: &self.on.manifest,
                reads: &self.reads,
                known: &self.room.known,
                seen: &self.seen,
                gap: GAP,
                guard: self.guard.clone(),
            };
            let ended = match made {
                Ok(()) => run::run(start, &mut says, &mut stop).await,
                Err(why) => Ended::Failed(format!("has no folder: {why}")),
            };
            let Ended::Failed(why) = ended else { return };
            let why = self.session.redact_text(&why);
            let times = {
                let mut failed = lock(&self.room.failed);
                let failed = failed.entry(self.on.kept.name.clone()).or_default();
                if failed.digest != self.on.kept.digest {
                    *failed = Failed {
                        digest: self.on.kept.digest.clone(),
                        ..Failed::default()
                    };
                }
                failed.times += 1;
                failed.why.clone_from(&why);
                failed.times
            };
            if times >= FAILS {
                let name = &self.on.kept.name;
                let warning = Warning::new(
                    format!(
                        "The widget {name} failed {FAILS} times and is off until /reload: it {why}"
                    ),
                    "ask Servo to fix it, or look at /widgets",
                );
                // Its rows go, and so does whoever waits for it.
                drop(says);
                let _ = self.session.log_warning(ID, &warning).await;
                self.room.poke.notify_one();
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(AGAIN * times) => {}
                () = run::told_to_stop(&mut stop) => return,
            }
        }
    }
}

/// Which of `known` a widget is told first.
pub(crate) fn known() -> Known {
    Arc::new(Mutex::new(BTreeMap::new()))
}

#[cfg(test)]
mod tests;

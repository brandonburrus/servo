//! An executor that can be told to keep the project as it is, and what tells it.

mod ignored;

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::{
    Capabilities, Confinement, Denial, Error, ExecChild, Executor, ExecutorInfo, FileAccess,
    HoldRequest, Listener, ProjectHold, Reaped, Result, SandboxPosture, SpawnSpec,
};

/// The folders a note names, at most.
const NAMED_FOLDERS: usize = 6;

/// Makes an executor under which only the given folders of the project can be written.
pub type MakeHeld = Box<dyn Fn(Vec<PathBuf>) -> Result<Arc<dyn Executor>> + Send + Sync>;

/// Makes executors that keep a project as it is.
pub struct HeldExecutors {
    make: MakeHeld,
    /// Whether they can keep a command to that.
    enforced: bool,
}

impl fmt::Debug for HeldExecutors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeldExecutors")
            .field("enforced", &self.enforced)
            .finish_non_exhaustive()
    }
}

impl HeldExecutors {
    #[must_use]
    pub fn new(make: MakeHeld, enforced: bool) -> Self {
        Self { make, enforced }
    }
}

/// Whether a plugin keeps the commands of a session from changing its project.
///
/// What starts the session's commands and what decides about them share one, so all of them
/// change at once.
#[derive(Default)]
pub struct Hold(Mutex<State>);

#[derive(Default)]
struct State {
    executors: Option<HeldExecutors>,
    held: Option<Held>,
    /// All that were made, since one still serves the network of what it started.
    earlier: Vec<Arc<dyn Executor>>,
}

struct Held {
    request: HoldRequest,
    /// The folders that git ignores, absolute.
    folders: Vec<PathBuf>,
    /// Whether git was asked for them since the session was opened.
    looked: bool,
    /// Whether the project is in a git repository, once it was looked at.
    git: bool,
    executor: Option<Arc<dyn Executor>>,
}

impl fmt::Debug for Hold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let by = self.by();
        f.debug_struct("Hold").field("by", &by).finish()
    }
}

impl State {
    /// What the held commands start with, made when it is not there yet.
    fn executor(&mut self) -> Result<Option<Arc<dyn Executor>>> {
        let Some(held) = &mut self.held else {
            return Ok(None);
        };
        if held.executor.is_none() {
            let Some(executors) = &self.executors else {
                return Err(Error::Invalid(
                    "the project is held, and nothing here can keep commands from changing it"
                        .to_owned(),
                ));
            };
            let made = (executors.make)(held.folders.clone())?;
            self.earlier.push(Arc::clone(&made));
            held.executor = Some(made);
        }
        Ok(held.executor.clone())
    }
}

impl Hold {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Make the executors of a held project with `executors` from now on.
    pub fn install(&self, executors: HeldExecutors) {
        let mut state = self.state();
        state.executors = Some(executors);
        if let Some(held) = &mut state.held {
            held.executor = None;
        }
    }

    #[must_use]
    pub fn is_on(&self) -> bool {
        self.state().held.is_some()
    }

    /// The plugin that holds the project.
    #[must_use]
    pub fn by(&self) -> Option<String> {
        let state = self.state();
        state.held.as_ref().map(|held| held.request.plugin.clone())
    }

    /// Hold the project for `request`, with nothing in it open.
    pub fn start(&self, request: HoldRequest) -> Result<()> {
        let mut state = self.state();
        if let Some(held) = &state.held
            && held.request.plugin != request.plugin
        {
            return Err(Error::Invalid(format!(
                "the {} plugin holds the project already",
                held.request.plugin
            )));
        }
        let before = state.held.replace(Held {
            request,
            folders: Vec::new(),
            looked: false,
            git: false,
            executor: None,
        });
        // One that cannot be made is known now, and not at the next command.
        if let Err(error) = state.executor() {
            state.held = before;
            return Err(error);
        }
        Ok(())
    }

    /// Hold it as the log of the session says. What opens the project again is looked up
    /// before the next turn.
    pub fn restore(&self, request: HoldRequest) {
        self.state().held = Some(Held {
            request,
            folders: Vec::new(),
            looked: false,
            git: false,
            executor: None,
        });
    }

    /// Let go of the project, when it is `plugin` that holds it.
    pub fn end(&self, plugin: &str) -> bool {
        let mut state = self.state();
        let its = matches!(&state.held, Some(held) if held.request.plugin == plugin);
        if its {
            state.held = None;
        }
        its
    }

    /// Whether git has to be asked which folders it ignores.
    pub(crate) fn has_to_look(&self) -> bool {
        matches!(&self.state().held, Some(held) if !held.looked)
    }

    /// Ask git which folders of `cwd` it ignores, and open them. `env` is the environment of
    /// the session's commands. When git does not answer, nothing is opened.
    pub(crate) async fn look(&self, cwd: &Path, env: Vec<(String, String)>) {
        let (executor, enforced) = {
            let mut state = self.state();
            let enforced = state.executors.as_ref().is_some_and(|it| it.enforced);
            (state.executor().ok().flatten(), enforced)
        };
        let Some(executor) = executor else {
            return;
        };
        let git = ignored::is_in_git(cwd);
        let folders = if git && enforced {
            // It runs held as well, so a program that the repository's config names for it
            // can change nothing either.
            ignored::folders(&Confinement::new(executor, env), cwd).await
        } else {
            Vec::new()
        };
        let mut state = self.state();
        let Some(held) = &mut state.held else {
            return;
        };
        held.looked = true;
        held.git = git;
        if !folders.is_empty() {
            held.folders = folders;
            held.executor = None;
            if state.executor().is_err()
                && let Some(held) = &mut state.held
            {
                held.folders = Vec::new();
            }
        }
    }

    /// What is held and what is open, for a session that works in `cwd`.
    #[must_use]
    pub fn standing(&self, cwd: &Path) -> Option<ProjectHold> {
        let mut state = self.state();
        let enforced = state.executors.as_ref().is_some_and(|it| it.enforced);
        let writable = match state.executor() {
            Ok(Some(executor)) => executor.posture().writable_paths,
            _ => Vec::new(),
        };
        let held = state.held.as_ref()?;
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let writable: Vec<PathBuf> = writable.iter().map(|it| real(Path::new(it))).collect();
        // The executor opens none that it has to keep closed.
        let folders = held
            .folders
            .iter()
            .filter(|folder| writable.contains(&real(folder)))
            .map(|folder| {
                let named = folder.strip_prefix(cwd).unwrap_or(folder);
                format!("{}/", named.display())
            })
            .collect();
        Some(ProjectHold::new(
            held.request.plugin.clone(),
            enforced,
            held.git,
            folders,
        ))
    }

    /// What a command that could not write is told.
    #[must_use]
    pub fn note(&self, cwd: &Path) -> Option<String> {
        let folders = self.standing(cwd)?.folders;
        let state = self.state();
        let request = &state.held.as_ref()?.request;
        let mut places = request.places.clone();
        let more = folders.len().saturating_sub(NAMED_FOLDERS);
        places.extend(folders.into_iter().take(NAMED_FOLDERS));
        if more > 0 {
            places.push(format!("{more} other folders that git ignores"));
        }
        let places = listed(&places, "or");
        Some(format!("{} Write to {places}.", request.why))
    }
}

/// `a`, `a or b`, or `a, b, or c`.
fn listed(places: &[String], word: &str) -> String {
    match places {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} {word} {two}"),
        [first @ .., last] => format!("{}, {word} {last}", first.join(", ")),
    }
}

/// Whether a session has no write access to its project, whenever it is asked.
#[derive(Clone, Debug, Default)]
pub(crate) struct ReadOnly {
    /// Whether it never has.
    pub(crate) always: bool,
    pub(crate) hold: Arc<Hold>,
}

impl ReadOnly {
    pub(crate) fn is_on(&self) -> bool {
        self.always || self.hold.is_on()
    }
}

/// Starts what `inner` starts, or what the held executor does while `hold` is on.
///
/// What the owner typed is not held. What a plugin starts is, since that can run what the model
/// wrote: the check of a goal, a hook, and a program that a folder of the project is searched for.
pub struct Holding {
    inner: Arc<dyn Executor>,
    hold: Arc<Hold>,
}

impl fmt::Debug for Holding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Holding")
            .field("inner", &self.inner.id())
            .field("hold", &self.hold)
            .finish()
    }
}

impl Holding {
    #[must_use]
    pub fn new(inner: Arc<dyn Executor>, hold: Arc<Hold>) -> Self {
        Self { inner, hold }
    }

    /// The one in use. One that cannot be made shows as the ordinary one, and starts nothing.
    fn current(&self) -> Arc<dyn Executor> {
        let held = self.hold.state().executor();
        held.ok().flatten().unwrap_or_else(|| self.inner.clone())
    }
}

impl Executor for Holding {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn info(&self) -> ExecutorInfo {
        self.inner.info()
    }

    fn posture(&self) -> SandboxPosture {
        self.current().posture()
    }

    fn is_held(&self) -> bool {
        self.hold.is_on()
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        if matches!(spec.files, FileAccess::Unrestricted) {
            return self.inner.spawn(spec);
        }
        let held = self.hold.state().executor()?;
        held.as_ref().unwrap_or(&self.inner).spawn(spec)
    }

    fn reap(&self, guard: &Path) -> Result<Reaped> {
        self.inner.reap(guard)
    }

    fn prepare(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        let current = self.current();
        Box::pin(async move { current.prepare().await })
    }

    fn grant_for(&self, denials: &[Denial]) -> Option<Capabilities> {
        self.current().grant_for(denials)
    }

    fn listening(&self, ports: &[u16]) -> Result<Vec<Listener>> {
        self.inner.listening(ports)
    }
}

#[cfg(test)]
mod tests;

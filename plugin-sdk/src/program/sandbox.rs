//! Places for commands to run in that a plugin has.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use futures::future::{BoxFuture, join_all};
use tokio::task::JoinHandle;

use super::connection::locked;
use crate::protocol::plugins::{Done, OfferedSandbox, SandboxAt, SandboxOpened, StopInSandbox};

type Run<Given, T> = Arc<dyn Fn(Given) -> BoxFuture<'static, Result<T, String>> + Send + Sync>;

/// Where commands run when `sandbox.mode` in the config is the `mode` of this, such as a
/// container.
#[derive(Clone)]
pub struct Sandbox {
    pub(super) offered: OfferedSandbox,
    open: Run<SandboxAt, OpenSandbox>,
}

impl fmt::Debug for Sandbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.offered.fmt(f)
    }
}

impl Sandbox {
    /// One that `open` gets ready before the first command of a session or of an agent. `about`
    /// is one line on where commands run, for the owner and the model.
    ///
    /// Commands wait for `open`. When none does any more, it still runs to its end.
    #[must_use]
    pub fn new<Fut, E>(
        mode: impl Into<String>,
        about: impl Into<String>,
        open: impl Fn(SandboxAt) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<OpenSandbox, E>> + Send + 'static,
        E: fmt::Display,
    {
        let (mode, about) = (mode.into(), about.into());
        Self {
            offered: filled!(OfferedSandbox { mode, about }),
            open: shown(open),
        }
    }

    pub(super) fn start(&self, at: SandboxAt) -> BoxFuture<'static, Result<OpenSandbox, String>> {
        (self.open)(at)
    }
}

/// A sandbox that is ready.
#[derive(Clone)]
pub struct OpenSandbox {
    opened: SandboxOpened,
    stop: Option<Run<(String, String), ()>>,
    close: Option<Run<(), ()>>,
}

impl fmt::Debug for OpenSandbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.opened.fmt(f)
    }
}

impl From<SandboxOpened> for OpenSandbox {
    fn from(opened: SandboxOpened) -> Self {
        Self {
            opened,
            stop: None,
            close: None,
        }
    }
}

impl OpenSandbox {
    /// One that a command gets into with the program and the arguments in `command`, which
    /// Servo puts the command after. [`SandboxOpened::command`] says what can be in them.
    #[must_use]
    pub fn new<T: Into<String>>(command: impl IntoIterator<Item = T>) -> Self {
        SandboxOpened::new(command).into()
    }

    /// End a command with everything it started. `stop` gets its run, which each of its
    /// processes has as the variable [`RUN_ENV`](super::RUN_ENV), and `INT`, `TERM`, or `KILL`.
    /// The command can be over already.
    #[must_use]
    pub fn on_stop<Fut, E>(
        mut self,
        stop: impl Fn(String, String) -> Fut + Send + Sync + 'static,
    ) -> Self
    where
        Fut: Future<Output = Result<(), E>> + Send + 'static,
        E: fmt::Display,
    {
        self.opened.stops = true;
        self.stop = Some(shown(move |(run, signal)| stop(run, signal)));
        self
    }

    /// Take the sandbox down. No command uses it any more.
    #[must_use]
    pub fn on_close<Fut, E>(mut self, close: impl Fn() -> Fut + Send + Sync + 'static) -> Self
    where
        Fut: Future<Output = Result<(), E>> + Send + 'static,
        E: fmt::Display,
    {
        self.close = Some(shown(move |()| close()));
        self
    }
}

fn shown<Given, T, Fut, E>(run: impl Fn(Given) -> Fut + Send + Sync + 'static) -> Run<Given, T>
where
    Given: 'static,
    T: 'static,
    Fut: Future<Output = Result<T, E>> + Send + 'static,
    E: fmt::Display,
{
    Arc::new(move |given| {
        let running = run(given);
        Box::pin(async move { running.await.map_err(|error| error.to_string()) })
    })
}

/// The sandboxes that there are, by their numbers.
#[derive(Clone, Default)]
pub(super) struct Inside(Arc<Mutex<Kept>>);

#[derive(Default)]
struct Kept {
    ready: HashMap<u64, OpenSandbox>,
    /// What gets one ready or takes one down, which the end waits for.
    working: Vec<JoinHandle<()>>,
}

impl Inside {
    pub(super) async fn open(
        &self,
        number: u64,
        opening: BoxFuture<'static, Result<OpenSandbox, String>>,
    ) -> Result<SandboxOpened, String> {
        let (tell, answer) = tokio::sync::oneshot::channel();
        let inside = self.clone();
        self.work(async move {
            let opened = match opening.await {
                Ok(place) => {
                    let opened = place.opened.clone();
                    locked(&inside.0).ready.insert(number, place);
                    Ok(opened)
                }
                Err(why) => Err(why),
            };
            // Nobody waits for it any more.
            if tell.send(opened).is_err() {
                let _ = inside.take_down(number).await;
            }
        });
        let stopped = || Err("the plugin failed".to_owned());
        answer.await.unwrap_or_else(|_| stopped())
    }

    /// Do `work` to its end, whoever waits for it.
    fn work(&self, work: impl Future<Output = ()> + Send + 'static) {
        let mut kept = locked(&self.0);
        kept.working.retain(|it| !it.is_finished());
        kept.working.push(tokio::spawn(work));
    }

    pub(super) async fn stop(&self, asked: StopInSandbox) -> Result<Done, String> {
        let place = locked(&self.0).ready.get(&asked.sandbox).cloned();
        if let Some(stop) = place.and_then(|it| it.stop) {
            stop((asked.run, asked.signal)).await?;
        }
        Ok(Done::default())
    }

    pub(super) async fn close(&self, number: u64) -> Result<Done, String> {
        let (tell, answer) = tokio::sync::oneshot::channel();
        let inside = self.clone();
        self.work(async move {
            let _ = tell.send(inside.take_down(number).await);
        });
        let done = answer.await;
        done.unwrap_or(Ok(())).map(|()| Done::default())
    }

    async fn take_down(&self, number: u64) -> Result<(), String> {
        let place = locked(&self.0).ready.remove(&number);
        match place.and_then(|it| it.close) {
            Some(close) => close(()).await,
            None => Ok(()),
        }
    }

    /// Take down every one, and those that are still getting ready.
    pub(super) async fn close_all(&self) {
        let working = std::mem::take(&mut locked(&self.0).working);
        join_all(working).await;
        let ready: Vec<u64> = locked(&self.0).ready.keys().copied().collect();
        join_all(ready.into_iter().map(|number| self.take_down(number))).await;
    }
}

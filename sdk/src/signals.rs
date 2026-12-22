//! Process signals a surface treats as a request to stop the session it runs.
//!
//! A frontend owns the loop and the terminal, so it is the one that has to catch
//! termination signals and turn them into an ordinary teardown: the open turn is
//! interrupted, children are stopped, and the session is closed before the
//! process leaves. The CLI and the TUI share this watcher so they agree on which
//! signals mean that and on how many requests a process takes before it stops
//! waiting.

use tokio::sync::mpsc::{self, UnboundedReceiver};

/// A termination signal that asks a running surface to stop gracefully.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ShutdownSignal {
    /// Ctrl-C or a direct `SIGINT`.
    Interrupt,
    /// `SIGTERM`: what `timeout`, CI cancellation, and `docker stop` send.
    Terminate,
    /// `SIGHUP`: the controlling terminal or SSH connection went away.
    Hangup,
    /// `SIGQUIT`: a terminal user asking a foreground process to quit.
    Quit,
}

/// A signal watcher shared by the CLI and the TUI.
///
/// Dropping the watcher stops the tasks that wait on the platform signal
/// streams. A watcher that could not install any handler is `None`, so the
/// caller keeps its ordinary default signal behavior instead of silently
/// ignoring termination.
#[derive(Debug)]
pub struct SignalWatcher {
    receiver: UnboundedReceiver<ShutdownSignal>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl SignalWatcher {
    /// Start watching every termination signal this platform supports.
    ///
    /// This must be called from inside a Tokio runtime with the signal driver
    /// enabled. Returns `None` outside one or when no signal stream can be
    /// installed.
    #[must_use]
    pub fn install() -> Option<Self> {
        if tokio::runtime::Handle::try_current().is_err() {
            return None;
        }
        let (sender, receiver) = mpsc::unbounded_channel();
        let tasks = install_platform(sender);
        if tasks.is_empty() {
            return None;
        }
        Some(Self { receiver, tasks })
    }

    /// The next termination signal, in arrival order.
    ///
    /// `None` means every platform stream ended; a caller waiting on this is
    /// meant to keep running with its ordinary behavior rather than treat it as
    /// a signal.
    pub async fn recv(&mut self) -> Option<ShutdownSignal> {
        self.receiver.recv().await
    }
}

impl Drop for SignalWatcher {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

#[cfg(unix)]
fn install_platform(
    sender: mpsc::UnboundedSender<ShutdownSignal>,
) -> Vec<tokio::task::JoinHandle<()>> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut tasks = Vec::new();
    for (kind, platform) in [
        (ShutdownSignal::Interrupt, SignalKind::interrupt()),
        (ShutdownSignal::Terminate, SignalKind::terminate()),
        (ShutdownSignal::Hangup, SignalKind::hangup()),
        (ShutdownSignal::Quit, SignalKind::quit()),
    ] {
        let Ok(mut stream) = signal(platform) else {
            continue;
        };
        let sender = sender.clone();
        tasks.push(tokio::spawn(async move {
            while stream.recv().await.is_some() {
                if sender.send(kind).is_err() {
                    break;
                }
            }
        }));
    }
    tasks
}

#[cfg(not(unix))]
fn install_platform(
    sender: mpsc::UnboundedSender<ShutdownSignal>,
) -> Vec<tokio::task::JoinHandle<()>> {
    vec![tokio::spawn(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            if sender.send(ShutdownSignal::Interrupt).is_err() {
                break;
            }
        }
    })]
}

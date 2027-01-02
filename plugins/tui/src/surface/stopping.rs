//! Stopping for the shell and going on again, as `kill -TSTP` and a job's `fg` have it.
//!
//! A process that stops with the terminal still taken leaves the shell one that is raw and
//! reports the mouse. So the signal is caught, and the process stops itself once the terminal
//! was given back. While another program has the terminal there is nothing to give back: an
//! editor that stops takes the whole job with it, and this stops at once.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use nix::sys::signal::{Signal, kill, raise};
use nix::unistd::{Pid, getpgrp, getsid};
use tokio::signal::unix::{SignalKind, signal};

use super::Shared;

impl Shared {
    /// Catch the signal from now on, for as long as the process goes on.
    pub(crate) fn heeds_stops(self: &Arc<Self>) {
        let Ok(mut asked) = signal(SignalKind::from_raw(Signal::SIGTSTP as i32)) else {
            return;
        };
        let shared = Arc::downgrade(self);
        tokio::spawn(async move {
            while asked.recv().await.is_some() {
                match shared.upgrade().filter(|shared| shared.has_the_terminal()) {
                    Some(shared) => shared.stop_asked.notify_one(),
                    None => stop(),
                }
            }
        });
    }

    /// Stop for the key of it, or say why that cannot be.
    pub(crate) fn suspends(&self) {
        if !has_a_shell() {
            self.app().warning(
                "There is no shell to go back to",
                "Servo was not started from one, so nothing could make it go on",
            );
            return;
        }
        self.stops_its_job.store(true, Ordering::Relaxed);
        self.stop_asked.notify_one();
    }

    /// Wait until somebody wants the process stopped while it has the terminal.
    pub(crate) async fn stop_asked(&self) {
        self.stop_asked.notified().await;
    }

    /// Stop, with the terminal given back until the process is told to go on.
    pub(crate) async fn stops(&self) {
        // One that cannot be taken back is said at the next frame, which fails.
        let job = self.stops_its_job.swap(false, Ordering::Relaxed);
        let stop = if job { stop_the_job } else { stop };
        let _ = self.lent(async { stop() }).await;
    }

    fn has_the_terminal(&self) -> bool {
        self.screen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .is_taken()
    }
}

/// Stop the process here, until it is told to go on.
fn stop() {
    let _ = raise(Signal::SIGSTOP);
}

/// Stop all that the shell started with the process, as a terminal does for Ctrl+Z. A script
/// around it would otherwise go on, and the shell would wait for that one.
fn stop_the_job() {
    let _ = kill(Pid::from_raw(0), Signal::SIGSTOP);
    // Another thread may be the one that takes it, a moment after this one is back.
    std::thread::sleep(Duration::from_millis(20));
}

/// Whether a shell that can make the process go on again started it. Without one, such as in a
/// terminal window that has only Servo in it, its session is its own.
fn has_a_shell() -> bool {
    getsid(None).is_ok_and(|session| session != getpgrp())
}

//! The accept loop, and the bounds on the connections it serves.

use std::collections::HashMap;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::NetworkPolicy;

use super::Credentials;
use super::request::{handle_connection, reject};
use super::upstream::Resolver;
use crate::audit::Audit;

#[derive(Clone)]
pub(crate) struct Connections {
    inner: Arc<ConnectionsInner>,
}

struct ConnectionsInner {
    streams: Mutex<HashMap<u64, Tracked>>,
    next_id: AtomicU64,
    stopping: Arc<AtomicBool>,
}

/// An open stream, and the credential it was opened with, once that is known.
struct Tracked {
    stream: TcpStream,
    holder: Option<String>,
}

impl Connections {
    pub(crate) fn new(stopping: Arc<AtomicBool>) -> Self {
        Self {
            inner: Arc::new(ConnectionsInner {
                streams: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(0),
                stopping,
            }),
        }
    }

    fn register(&self, stream: &TcpStream, holder: Option<&str>) -> Option<u64> {
        let clone = stream.try_clone().ok()?;
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut streams = self
            .inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.inner.stopping.load(Ordering::SeqCst) {
            drop(streams);
            let _ = clone.shutdown(Shutdown::Both);
            return None;
        }
        let holder = holder.map(str::to_owned);
        let stream = clone;
        streams.insert(id, Tracked { stream, holder });
        Some(id)
    }

    /// Note that the streams `ids` were opened with the credential `holder`.
    fn hold(&self, ids: &[u64], holder: &str) {
        let mut streams = self
            .inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for id in ids {
            if let Some(tracked) = streams.get_mut(id) {
                tracked.holder = Some(holder.to_owned());
            }
        }
    }

    /// Shut down the streams that were opened with the credential `holder`.
    pub(super) fn shutdown_of(&self, holder: &str) {
        let streams = self
            .inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for tracked in streams.values() {
            if tracked.holder.as_deref() == Some(holder) {
                let _ = tracked.stream.shutdown(Shutdown::Both);
            }
        }
    }

    fn remove(&self, id: u64) {
        self.inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&id);
    }

    pub(super) fn shutdown_all(&self) {
        let streams = self
            .inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for tracked in streams.values() {
            let _ = tracked.stream.shutdown(Shutdown::Both);
        }
    }

    pub(super) fn clear(&self) {
        self.inner
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    pub(super) fn is_stopping(&self) -> bool {
        self.inner.stopping.load(Ordering::SeqCst)
    }
}

pub(crate) struct Tracker<'a> {
    connections: &'a Connections,
    ids: Vec<u64>,
    holder: Option<String>,
}

impl<'a> Tracker<'a> {
    pub(crate) fn new(connections: &'a Connections) -> Self {
        Self {
            connections,
            ids: Vec::new(),
            holder: None,
        }
    }

    pub(crate) fn track(&mut self, stream: &TcpStream) {
        if let Some(id) = self.connections.register(stream, self.holder.as_deref()) {
            self.ids.push(id);
        }
    }

    /// Everything tracked, now and later, was opened with the credential `holder` and ends
    /// when that is revoked.
    pub(crate) fn held_by(&mut self, holder: &str) {
        self.connections.hold(&self.ids, holder);
        self.holder = Some(holder.to_owned());
    }
}

impl Drop for Tracker<'_> {
    fn drop(&mut self) {
        for id in self.ids.drain(..) {
            self.connections.remove(id);
        }
    }
}

#[derive(Clone)]
pub(crate) struct Handlers {
    inner: Arc<HandlersInner>,
}

struct HandlersInner {
    active: Mutex<usize>,
    idle: Condvar,
}

pub(crate) const MAX_ACTIVE_HANDLERS: usize = 128;

impl Handlers {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(HandlersInner {
                active: Mutex::new(0),
                idle: Condvar::new(),
            }),
        }
    }

    fn try_enter(&self) -> bool {
        let mut active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *active >= MAX_ACTIVE_HANDLERS {
            return false;
        }
        *active += 1;
        true
    }

    fn leave(&self) {
        let mut active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *active = active.saturating_sub(1);
        if *active == 0 {
            self.inner.idle.notify_all();
        }
    }

    pub(super) fn wait_idle(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *active > 0 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            if remaining.is_zero() {
                break;
            }
            let (guard, _) = self
                .inner
                .idle
                .wait_timeout(active, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            active = guard;
        }
    }
}

struct HandlerGuard {
    handlers: Handlers,
}

impl Drop for HandlerGuard {
    fn drop(&mut self) {
        self.handlers.leave();
    }
}

pub(crate) struct AcceptState {
    pub(crate) policy: Arc<NetworkPolicy>,
    pub(crate) audit: Audit,
    pub(crate) credentials: Credentials,
    pub(crate) connections: Connections,
    pub(crate) handlers: Handlers,
    pub(crate) resolver: Resolver,
}

pub(crate) fn accept_loop(listener: TcpListener, shutdown: Arc<AtomicBool>, state: AcceptState) {
    accept_loop_with(|| listener.accept(), shutdown, state);
}

pub(crate) fn accept_loop_with<F>(mut accept: F, shutdown: Arc<AtomicBool>, state: AcceptState)
where
    F: FnMut() -> std::io::Result<(TcpStream, SocketAddr)>,
{
    let AcceptState {
        policy,
        audit,
        credentials,
        connections,
        handlers,
        resolver,
    } = state;
    let mut backoff = Duration::from_millis(20);
    while !shutdown.load(Ordering::SeqCst) {
        match accept() {
            Ok((mut stream, _)) => {
                backoff = Duration::from_millis(20);
                if !handlers.try_enter() {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                    let _ = reject(&mut stream, 503, "Service Unavailable");
                    continue;
                }
                let policy = Arc::clone(&policy);
                let audit = audit.clone();
                let credentials = Arc::clone(&credentials);
                let connections = connections.clone();
                let guard_handlers = handlers.clone();
                let resolver = resolver.clone();
                let spawned = std::thread::Builder::new()
                    .name("servo-egress-connection".to_owned())
                    .spawn(move || {
                        let _guard = HandlerGuard {
                            handlers: guard_handlers,
                        };
                        let _ = handle_connection(
                            stream,
                            &policy,
                            &audit,
                            &credentials,
                            &connections,
                            &resolver,
                        );
                    });
                if spawned.is_err() {
                    handlers.leave();
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_millis(500));
            }
        }
    }
}

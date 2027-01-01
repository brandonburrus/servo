//! The loopback egress broker: its lifecycle and per-spawn credentials.

pub(crate) mod framing;
pub(crate) mod request;
pub(crate) mod server;
pub(crate) mod upstream;

use std::collections::HashMap;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD as URL64};
use servo_agent_plugin_sdk::{
    AuditSink, Denial, Error, HostPort, NetworkPolicy, Result, SessionId, TextRedactor,
};

use self::server::{AcceptState, Connections, Handlers, accept_loop};
use self::upstream::Resolver;
use crate::audit::Audit;
use crate::validate_policy;

/// What one spawn's proxy credential stands for.
#[derive(Clone, Debug, Default)]
pub(crate) struct Credential {
    command_id: Option<String>,
    /// Hosts granted to this spawn on top of the allowlist.
    extra_allow: Vec<HostPort>,
    /// What the broker refused it, bounded and without repeats.
    refused: Vec<Denial>,
}

/// What one spawn shows the broker. It ends with the spawn's child, or something left in the
/// background would keep the allowlist and the extra hosts.
pub(crate) struct Pass {
    broker: Arc<Broker>,
    token: String,
}

impl Pass {
    /// Name `broker` in `env` as the proxy of one spawn that may also reach `extra_allow`.
    pub(crate) fn name_in(
        broker: &Arc<Broker>,
        env: &mut Vec<(String, String)>,
        command_id: Option<&str>,
        extra_allow: Vec<HostPort>,
    ) -> Result<Self> {
        Ok(Self {
            token: broker.name_in(env, command_id, extra_allow)?,
            broker: Arc::clone(broker),
        })
    }

    /// What the spawn was refused since this was last asked.
    pub(crate) fn refusals(&self) -> Vec<Denial> {
        self.broker.refusals(&self.token)
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        self.broker.revoke(&self.token);
    }
}

/// Where programs look for a proxy.
const PROXY_VARIABLES: [&str; 6] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
];

/// The refusals kept for one spawn, at most.
pub(crate) const REFUSALS_PER_CREDENTIAL: usize = 32;

pub(crate) type Credentials = Arc<Mutex<HashMap<String, Credential>>>;

/// The `Proxy-Authorization` value a minted token is presented as.
fn proxy_header(token: &str) -> String {
    format!("Basic {}", BASE64.encode(format!("servo:{token}")))
}

/// A loopback HTTP/CONNECT proxy enforcing the allowlist.
pub(crate) struct Broker {
    pub(crate) port: u16,
    shutdown: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    policy: Arc<NetworkPolicy>,
    audit: Audit,
    pub(crate) credentials: Credentials,
    connections: Connections,
    handlers: Handlers,
    resolver: Resolver,
}

impl std::fmt::Debug for Broker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Broker").field("port", &self.port).finish()
    }
}

impl Broker {
    #[cfg(test)]
    pub(crate) fn start(
        policy: NetworkPolicy,
        audit_path: Option<PathBuf>,
        sink: Option<Arc<dyn AuditSink>>,
        session_id: Option<SessionId>,
        redactor: Option<Arc<dyn TextRedactor>>,
    ) -> Result<Self> {
        Self::start_with(
            policy,
            audit_path,
            sink,
            session_id,
            redactor,
            Resolver::system(),
        )
    }

    pub(crate) fn start_with(
        policy: NetworkPolicy,
        audit_path: Option<PathBuf>,
        sink: Option<Arc<dyn AuditSink>>,
        session_id: Option<SessionId>,
        redactor: Option<Arc<dyn TextRedactor>>,
        resolver: Resolver,
    ) -> Result<Self> {
        validate_policy(&policy)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|error| {
            Error::Process(format!("could not start the egress broker: {error}"))
        })?;
        let port = listener
            .local_addr()
            .map_err(|error| Error::Process(format!("could not read the broker address: {error}")))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|error| Error::Process(format!("could not configure the broker: {error}")))?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let connections = Connections::new(Arc::clone(&shutdown));
        let handlers = Handlers::new();
        let policy = Arc::new(policy);
        let audit = Audit {
            path: audit_path,
            sink,
            session_id,
            redactor,
        };
        let credentials: Credentials = Arc::new(Mutex::new(HashMap::new()));
        let broker = Self {
            port,
            shutdown: Arc::clone(&shutdown),
            thread: Mutex::new(None),
            policy,
            audit,
            credentials,
            connections: connections.clone(),
            handlers: handlers.clone(),
            resolver,
        };
        let stop = broker.shutdown.clone();
        let policy = broker.policy.clone();
        let audit = broker.audit.clone();
        let credentials = broker.credentials.clone();
        let accept_connections = connections;
        let accept_handlers = handlers;
        let accept_resolver = broker.resolver.clone();
        let handle = std::thread::Builder::new()
            .name("servo-egress-broker".to_owned())
            .spawn(move || {
                accept_loop(
                    listener,
                    stop,
                    AcceptState {
                        policy,
                        audit,
                        credentials,
                        connections: accept_connections,
                        handlers: accept_handlers,
                        resolver: accept_resolver,
                    },
                );
            })
            .map_err(|error| {
                Error::Process(format!("could not start the broker thread: {error}"))
            })?;
        *broker
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
        Ok(broker)
    }

    /// Mint a proxy credential for one spawned command and remember the command
    /// it names, so a denial can be attributed without ever logging the secret.
    pub(crate) fn credential(
        &self,
        command_id: Option<&str>,
        extra_allow: Vec<HostPort>,
    ) -> Result<String> {
        let mut bytes = [0_u8; 24];
        getrandom::fill(&mut bytes).map_err(|error| {
            Error::Process(format!("could not create broker credentials: {error}"))
        })?;
        let token = URL64.encode(bytes);
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                proxy_header(&token),
                Credential {
                    command_id: command_id.map(str::to_owned),
                    extra_allow,
                    refused: Vec::new(),
                },
            );
        Ok(token)
    }

    /// Name the broker in `env` as the proxy of one spawn, with a credential of its own, which
    /// this returns.
    pub(crate) fn name_in(
        &self,
        env: &mut Vec<(String, String)>,
        command_id: Option<&str>,
        extra_allow: Vec<HostPort>,
    ) -> Result<String> {
        let token = self.credential(command_id, extra_allow)?;
        env.retain(|(key, _)| !key.eq_ignore_ascii_case("no_proxy"));
        for name in PROXY_VARIABLES {
            env.retain(|(key, _)| key != name);
            let address = format!("http://servo:{token}@127.0.0.1:{}", self.port);
            env.push((name.to_owned(), address));
        }
        Ok(token)
    }

    /// What the holder of `token` was refused since it was last asked.
    pub(crate) fn refusals(&self, token: &str) -> Vec<Denial> {
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(&proxy_header(token))
            .map(|credential| std::mem::take(&mut credential.refused))
            .unwrap_or_default()
    }

    /// Refuse the holder of `token` from here on, and end what it has open.
    pub(crate) fn revoke(&self, token: &str) {
        let holder = proxy_header(token);
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&holder);
        self.connections.shutdown_of(&holder);
    }

    pub(crate) fn stop(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = handle.join();
        }
        self.connections.shutdown_all();
        self.handlers.wait_idle(Duration::from_secs(2));
        self.connections.shutdown_all();
        self.connections.clear();
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

//! Host-process sandbox executors, starting with macOS containment through `sandbox-exec`.
//!
//! Commands run under a generated seatbelt profile that permits writes only to
//! the workspace, the session directory, and temporary storage, denies reads of
//! protected user paths, and enforces the session network policy. The process
//! group guard and reap machinery comes from the SDK, so a confined command is
//! stopped on timeout and reconciled on resume exactly like an unconfined one.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD as URL64};
use servo_agent_sdk::{
    AuditSink, Error, ExecChild, Executor, ExecutorContext, ExecutorFactory, ExecutorInfo,
    HostPort, Manifest, NetworkDenial, NetworkMode, NetworkPolicy, Plugin, PluginConfig,
    ProcessExecutor, Registry, Result, SandboxPosture, SessionId, SpawnSpec,
};

/// The manifest id.
pub const PLUGIN_ID: &str = "sandbox";
/// The `sandbox.mode` value this plugin implements.
pub const EXECUTOR_ID: &str = "macos";

/// The base sandbox plugin, for the CLI composition root.
#[must_use]
pub fn sandbox_plugin() -> Arc<dyn Plugin> {
    Arc::new(Sandbox)
}

#[derive(Clone, Copy, Debug, Default)]
struct Sandbox;

impl Plugin for Sandbox {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Host-process sandbox executors (macOS sandbox-exec)",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.executor(Arc::new(MacosExecutorFactory));
        Ok(())
    }
}

struct MacosExecutorFactory;

impl ExecutorFactory for MacosExecutorFactory {
    fn id(&self) -> &str {
        EXECUTOR_ID
    }

    fn availability(&self) -> std::result::Result<(), String> {
        if !cfg!(target_os = "macos") {
            return Err("the macos executor runs only on macOS".to_owned());
        }
        if !Path::new("/usr/bin/sandbox-exec").exists() {
            return Err("`/usr/bin/sandbox-exec` is not installed".to_owned());
        }
        Ok(())
    }

    fn create(&self, context: &ExecutorContext) -> Result<Arc<dyn Executor>> {
        self.availability().map_err(|reason| {
            Error::Invalid(format!("the macos executor is unavailable: {reason}"))
        })?;
        let canonical =
            |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let mut protected = Vec::new();
        if let Some(home) = &context.home {
            for relative in [
                ".ssh",
                ".gnupg",
                "Library/Keychains",
                ".servo/config.json",
                ".servo/secrets.json",
                ".servo/credentials.json",
            ] {
                let path = home.join(relative);
                if path.exists() {
                    protected.push(canonical(&path));
                }
            }
            let sessions = home.join(".servo/sessions");
            if sessions.exists() {
                protected.push(canonical(&sessions));
            }
        }
        protected.dedup();
        let mut writable = vec![
            canonical(&context.workspace),
            canonical(&context.temp_dir),
            PathBuf::from("/private/tmp"),
        ];
        let own_session = context.session_dir.as_ref().map(|path| canonical(path));
        if let Some(session) = &own_session {
            writable.push(session.clone());
        }
        writable.dedup();

        let broker = if context.policy.mode == NetworkMode::Allowlist {
            Some(Arc::new(Broker::start(
                context.policy.clone(),
                context.audit_path.clone(),
                context.audit.clone(),
                context.session_id.clone(),
            )?))
        } else {
            None
        };
        let profile = Profile {
            writable,
            protected,
            own_session,
            policy: context.policy.clone(),
            broker_port: broker.as_ref().map(|broker| broker.port),
        };
        Ok(Arc::new(MacosExecutor {
            inner: ProcessExecutor::new(
                EXECUTOR_ID,
                ExecutorInfo::new(
                    true,
                    "macOS seatbelt: workspace, session, and temp writes only",
                ),
            ),
            profile,
            broker,
        }))
    }
}

struct MacosExecutor {
    inner: ProcessExecutor,
    profile: Profile,
    broker: Option<Arc<Broker>>,
}

impl std::fmt::Debug for MacosExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacosExecutor")
            .field("profile", &self.profile)
            .finish()
    }
}

impl Drop for MacosExecutor {
    fn drop(&mut self) {
        if let Some(broker) = &self.broker {
            broker.stop();
        }
    }
}

impl Executor for MacosExecutor {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn info(&self) -> ExecutorInfo {
        self.inner.info()
    }

    fn posture(&self) -> SandboxPosture {
        SandboxPosture {
            executor: EXECUTOR_ID.to_owned(),
            available: true,
            sandboxed: true,
            summary: "macOS seatbelt: workspace, session, and temp writes only".to_owned(),
            workspace: None,
            writable_paths: self.profile.writable.clone(),
            protected_paths: self.profile.protected.clone(),
            network: self.profile.policy.clone(),
            egress_broker: self
                .broker
                .as_ref()
                .map(|broker| format!("127.0.0.1:{}", broker.port)),
            hosted_boundary_outside_containment: true,
            escalation_grants: 0,
        }
    }

    fn spawn(&self, mut spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        if let Some(broker) = &self.broker {
            let token = broker.credential(spec.command_id.as_deref())?;
            let address = format!("servo:{token}@127.0.0.1:{}", broker.port);
            for name in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                spec.env.retain(|(key, _)| key != name);
                spec.env
                    .push((name.to_owned(), format!("http://{address}")));
            }
            spec.env
                .retain(|(key, _)| !key.eq_ignore_ascii_case("no_proxy"));
            spec.env
                .push(("NO_PROXY".to_owned(), "localhost,127.0.0.1,::1".to_owned()));
        }
        let socket = spec
            .env
            .iter()
            .find(|(key, _)| key == "SERVO_SOCKET")
            .map(|(_, value)| {
                std::fs::canonicalize(value)
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| value.clone())
            });
        let profile = self.profile.render(socket.as_deref());
        let original = SpawnSpec {
            program: spec.program,
            args: spec.args,
            cwd: spec.cwd,
            env: spec.env,
            stdin: spec.stdin,
            command_id: spec.command_id,
        };
        let wrapped = SpawnSpec {
            program: "/usr/bin/sandbox-exec".to_owned(),
            args: {
                let mut args = vec!["-p".to_owned(), profile, "--".to_owned()];
                args.push(original.program);
                args.extend(original.args);
                args
            },
            cwd: original.cwd,
            env: original.env,
            stdin: original.stdin,
            command_id: original.command_id,
        };
        self.inner.spawn(wrapped)
    }

    fn reap(&self, guard: &Path) -> Result<servo_agent_sdk::Reaped> {
        self.inner.reap(guard)
    }
}

#[derive(Debug)]
struct Profile {
    writable: Vec<PathBuf>,
    protected: Vec<PathBuf>,
    own_session: Option<PathBuf>,
    policy: NetworkPolicy,
    broker_port: Option<u16>,
}

fn quote(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

impl Profile {
    fn render(&self, socket: Option<&str>) -> String {
        let mut out = String::from(
            "(version 1)\n\
             (deny default)\n\
             (allow process*)\n\
             (allow signal (target self))\n\
             (allow sysctl-read)\n\
             (allow mach-lookup)\n\
             (allow file-read*)\n",
        );
        for path in &self.protected {
            if let Some(text) = path.to_str() {
                out.push_str(&format!("(deny file-read* (subpath {}))\n", quote(text)));
                out.push_str(&format!("(deny file-write* (subpath {}))\n", quote(text)));
            }
        }
        if let Some(path) = &self.own_session
            && let Some(text) = path.to_str()
        {
            out.push_str(&format!("(allow file-read* (subpath {}))\n", quote(text)));
        }
        for path in &self.writable {
            if let Some(text) = path.to_str() {
                out.push_str(&format!("(allow file-write* (subpath {}))\n", quote(text)));
            }
        }
        out.push_str("(allow file-write* (literal \"/dev/null\") (literal \"/dev/tty\"))\n");
        out.push_str("(allow file-read* (literal \"/dev/random\") (literal \"/dev/urandom\"))\n");
        if let Some(socket) = socket
            && self.policy.mode != NetworkMode::Open
        {
            let path = socket.trim();
            out.push_str(&format!(
                "(allow network-outbound (remote unix-socket (path {})))\n",
                quote(path)
            ));
        }
        match self.policy.mode {
            NetworkMode::Open => out.push_str("(allow network*)\n"),
            NetworkMode::Off => {}
            NetworkMode::Allowlist => {
                if let Some(port) = self.broker_port {
                    out.push_str(&format!(
                        "(allow network-outbound (remote ip \"localhost:{port}\"))\n"
                    ));
                }
            }
        }
        out
    }
}

type Credentials = Arc<Mutex<HashMap<String, Option<String>>>>;

/// A loopback HTTP/CONNECT proxy enforcing the allowlist.
struct Broker {
    port: u16,
    shutdown: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    policy: Arc<NetworkPolicy>,
    audit: Audit,
    credentials: Credentials,
}

impl std::fmt::Debug for Broker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Broker").field("port", &self.port).finish()
    }
}

impl Broker {
    fn start(
        policy: NetworkPolicy,
        audit_path: Option<PathBuf>,
        sink: Option<Arc<dyn AuditSink>>,
        session_id: Option<SessionId>,
    ) -> Result<Self> {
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
        let policy = Arc::new(policy);
        let audit = Audit {
            path: audit_path,
            sink,
            session_id,
        };
        let credentials: Credentials = Arc::new(Mutex::new(HashMap::new()));
        let broker = Self {
            port,
            shutdown: Arc::clone(&shutdown),
            thread: Mutex::new(None),
            policy,
            audit,
            credentials,
        };
        let stop = broker.shutdown.clone();
        let policy = broker.policy.clone();
        let audit = broker.audit.clone();
        let credentials = broker.credentials.clone();
        let handle = std::thread::Builder::new()
            .name("servo-egress-broker".to_owned())
            .spawn(move || accept_loop(listener, stop, policy, audit, credentials))
            .map_err(|error| {
                Error::Process(format!("could not start the broker thread: {error}"))
            })?;
        *broker.thread.lock().expect("broker thread lock") = Some(handle);
        Ok(broker)
    }

    /// Mint a proxy credential for one spawned command and remember the command
    /// it names, so a denial can be attributed without ever logging the secret.
    fn credential(&self, command_id: Option<&str>) -> Result<String> {
        let mut bytes = [0_u8; 24];
        getrandom::fill(&mut bytes).map_err(|error| {
            Error::Process(format!("could not create broker credentials: {error}"))
        })?;
        let token = URL64.encode(bytes);
        let header = format!("Basic {}", BASE64.encode(format!("servo:{token}")));
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(header, command_id.map(str::to_owned));
        Ok(token)
    }

    fn stop(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.thread.lock().expect("broker thread lock").take() {
            let _ = handle.join();
        }
        self.credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

fn accept_loop(
    listener: TcpListener,
    shutdown: Arc<AtomicBool>,
    policy: Arc<NetworkPolicy>,
    audit: Audit,
    credentials: Credentials,
) {
    while !shutdown.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let policy = Arc::clone(&policy);
                let audit = audit.clone();
                let credentials = Arc::clone(&credentials);
                let _ = std::thread::Builder::new()
                    .name("servo-egress-connection".to_owned())
                    .spawn(move || {
                        let _ = handle_connection(stream, &policy, &audit, &credentials);
                    });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break,
        }
    }
}

#[derive(Clone)]
struct Audit {
    path: Option<PathBuf>,
    sink: Option<Arc<dyn AuditSink>>,
    session_id: Option<SessionId>,
}

impl Audit {
    fn record(&self, host: &str, port: u16, reason: &str, command_id: Option<&str>) {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or_default();
        let mut line = format!("{{\"event\":\"sandbox.network.denied\",\"ts_ms\":{millis}");
        if let Some(session_id) = &self.session_id {
            line.push_str(&format!(
                ",\"session_id\":{}",
                json_string(&session_id.to_string())
            ));
        }
        if let Some(command_id) = command_id {
            line.push_str(&format!(",\"command_id\":{}", json_string(command_id)));
        }
        line.push_str(&format!(
            ",\"host\":{},\"port\":{port},\"reason\":{}}}\n",
            json_string(host),
            json_string(reason)
        ));
        if let Some(path) = &self.path {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(path)
            {
                let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
                let _ = file.write_all(line.as_bytes());
            }
        }
        if let Some(sink) = &self.sink {
            sink.record(&NetworkDenial {
                session_id: self.session_id.clone(),
                command_id: command_id.map(str::to_owned),
                host: host.to_owned(),
                port,
                reason: reason.to_owned(),
                timestamp_ms: u64::try_from(millis).unwrap_or(u64::MAX),
            });
        }
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' | '\r' => out.push(' '),
            ch if ch.is_control() => out.push(' '),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn handle_connection(
    mut client: TcpStream,
    policy: &NetworkPolicy,
    audit: &Audit,
    credentials: &Credentials,
) -> std::io::Result<()> {
    // A socket accepted from the nonblocking listener inherits that flag on
    // macOS, and the blocking reads and copies below need it cleared.
    client.set_nonblocking(false)?;
    client.set_read_timeout(Some(Duration::from_secs(30)))?;
    client.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut head = Vec::new();
    let mut buffer = [0_u8; 2048];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        if head.len() > 32 * 1024 {
            return reject(&mut client, 431, "Request Header Fields Too Large");
        }
        let read = client.read(&mut buffer)?;
        if read == 0 {
            return Ok(());
        }
        head.extend_from_slice(&buffer[..read]);
    }
    let split = head
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|position| position + 4)
        .unwrap_or(head.len());
    let head_text = String::from_utf8_lossy(&head[..split]).to_string();
    let mut lines = head_text.split("\r\n");
    let Some(request_line) = lines.next() else {
        return reject(&mut client, 400, "Bad Request");
    };
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target), Some(_version)) = (parts.next(), parts.next(), parts.next())
    else {
        return reject(&mut client, 400, "Bad Request");
    };
    let headers: Vec<&str> = lines.collect();
    let proxy_auth = headers.iter().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("proxy-authorization")
            .then(|| value.trim().to_owned())
    });
    let authenticated = {
        let guard = credentials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        proxy_auth
            .as_deref()
            .and_then(|value| guard.get(value).cloned())
    };
    let Some(command_id) = authenticated else {
        return reject_unauthorized(&mut client);
    };

    let (host, port) = if method.eq_ignore_ascii_case("CONNECT") {
        match HostPort::parse(target) {
            Some(rule) => (rule.host, rule.port.unwrap_or(443)),
            None => return reject(&mut client, 400, "Bad Request"),
        }
    } else {
        let header_host = headers.iter().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("host")
                .then(|| value.trim().to_owned())
        });
        let authority = if target.starts_with("http://") {
            target
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or("")
                .to_owned()
        } else {
            header_host.unwrap_or_default()
        };
        match HostPort::parse(&authority) {
            Some(rule) if !rule.host.is_empty() => (rule.host, rule.port.unwrap_or(80)),
            _ => return reject(&mut client, 400, "Bad Request"),
        }
    };

    if let Some(reason) = policy.denial_reason(&host, port) {
        audit.record(&host, port, reason, command_id.as_deref());
        return reject(&mut client, 403, "Forbidden");
    }

    let upstream = match TcpStream::connect((host.as_str(), port)) {
        Ok(stream) => stream,
        Err(_) => return reject(&mut client, 502, "Bad Gateway"),
    };
    if method.eq_ignore_ascii_case("CONNECT") {
        client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
        let mut upstream_reader = upstream.try_clone()?;
        let mut client_reader = client.try_clone()?;
        let mut upstream_writer = upstream;
        let mut client_writer = client;
        let reader = std::thread::spawn(move || {
            let _ = std::io::copy(&mut client_reader, &mut upstream_writer);
            let _ = upstream_writer.shutdown(Shutdown::Write);
        });
        let _ = std::io::copy(&mut upstream_reader, &mut client_writer);
        let _ = client_writer.shutdown(Shutdown::Write);
        let _ = reader.join();
        return Ok(());
    }

    let mut out = Vec::new();
    if target.starts_with("http://") {
        let path = target
            .trim_start_matches("http://")
            .split_once('/')
            .map(|(_, rest)| format!("/{rest}"))
            .unwrap_or_else(|| "/".to_owned());
        out.extend_from_slice(format!("{method} {path} HTTP/1.1\r\n").as_bytes());
    } else {
        out.extend_from_slice(format!("{method} {target} HTTP/1.1\r\n").as_bytes());
    }
    for line in headers {
        if let Some((name, _)) = line.split_once(':')
            && (name.eq_ignore_ascii_case("proxy-authorization")
                || name.eq_ignore_ascii_case("proxy-connection"))
        {
            continue;
        }
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    let mut upstream = upstream;
    upstream.write_all(&out)?;
    if head.len() > split {
        upstream.write_all(&head[split..])?;
    }
    let _ = std::io::copy(&mut upstream, &mut client);
    Ok(())
}

fn reject_unauthorized(client: &mut TcpStream) -> std::io::Result<()> {
    client.write_all(
        b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"servo\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    )
}

fn reject(client: &mut TcpStream, code: u16, reason: &str) -> std::io::Result<()> {
    let response =
        format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    client.write_all(response.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    use servo_agent_sdk::{HostPort, NetworkMode, NetworkPolicy};

    use super::*;

    fn policy(mode: NetworkMode, allow: &[&str], deny: &[&str]) -> NetworkPolicy {
        NetworkPolicy {
            mode,
            allow: allow
                .iter()
                .map(|rule| HostPort::parse(rule).expect("test rule"))
                .collect(),
            deny: deny
                .iter()
                .map(|rule| HostPort::parse(rule).expect("test rule"))
                .collect(),
        }
    }

    fn profile(policy: NetworkPolicy, broker_port: Option<u16>) -> String {
        Profile {
            writable: vec![PathBuf::from("/work")],
            protected: vec![PathBuf::from("/home/me/.ssh")],
            own_session: Some(PathBuf::from("/home/me/.servo/sessions/s")),
            policy,
            broker_port,
        }
        .render(Some("/home/me/.servo/sessions/s/socket"))
    }

    fn start(policy: NetworkPolicy, audit_path: Option<PathBuf>) -> Broker {
        Broker::start(policy, audit_path, None, None).expect("broker starts")
    }

    fn auth(broker: &Broker) -> String {
        let token = broker.credential(Some("call-1")).expect("credential");
        format!(
            "Proxy-Authorization: Basic {}",
            BASE64.encode(format!("servo:{token}"))
        )
    }

    #[test]
    fn profile_denies_by_default_and_allows_the_broker_on_localhost() {
        let rendered = profile(
            policy(NetworkMode::Allowlist, &["example.com"], &[]),
            Some(4321),
        );
        assert!(rendered.contains("(deny default)"));
        assert!(rendered.contains("(allow network-outbound (remote ip \"localhost:4321\"))"));
        assert!(!rendered.contains("127.0.0.1:4321"));
        assert!(
            rendered.contains("(remote unix-socket (path \"/home/me/.servo/sessions/s/socket\"))")
        );
        assert!(rendered.contains("(allow file-write* (subpath \"/work\"))"));
        assert!(rendered.contains("(deny file-read* (subpath \"/home/me/.ssh\"))"));
        assert!(rendered.contains("(allow file-read* (subpath \"/home/me/.servo/sessions/s\"))"));
        assert!(rendered.starts_with("(version 1)"));
    }

    #[test]
    fn profile_network_modes_render_off_and_open_without_a_broker_rule() {
        let off = profile(policy(NetworkMode::Off, &[], &[]), None);
        assert!(!off.contains("localhost"));
        assert!(!off.contains("(allow network*"));
        assert!(off.contains("(remote unix-socket (path \"/home/me/.servo/sessions/s/socket\"))"));
        let open = profile(policy(NetworkMode::Open, &[], &[]), None);
        assert!(open.contains("(allow network*)"));
        assert!(!open.contains("localhost:"));
    }

    #[test]
    fn profile_quotes_paths_with_spaces_and_quotes() {
        let rendered = Profile {
            writable: vec![PathBuf::from("/tmp/a \"b\" \\ c")],
            protected: Vec::new(),
            own_session: None,
            policy: NetworkPolicy::default(),
            broker_port: None,
        }
        .render(None);
        assert!(rendered.contains("(subpath \"/tmp/a \\\"b\\\" \\\\ c\")"));
    }

    #[derive(Default)]
    struct Captured(Mutex<Vec<NetworkDenial>>);

    impl AuditSink for Captured {
        fn record(&self, denial: &NetworkDenial) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(denial.clone());
        }
    }

    #[test]
    fn audit_lines_escape_and_keep_only_metadata() {
        let dir = std::env::temp_dir().join(format!("servo-macos-audit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("network-denials.jsonl");
        let captured = Arc::new(Captured::default());
        let audit = Audit {
            path: Some(path.clone()),
            sink: Some(captured.clone()),
            session_id: Some(SessionId::new("01SESSION")),
        };
        audit.record("evil\"host\n", 443, "not on allowlist", Some("call-9"));
        let text = std::fs::read_to_string(&path).expect("audit line");
        assert!(text.starts_with("{\"event\":\"sandbox.network.denied\""));
        assert!(text.contains("\"session_id\":\"01SESSION\""));
        assert!(text.contains("\"command_id\":\"call-9\""));
        assert!(text.contains("\"host\":\"evil\\\"host \""));
        assert!(text.contains("\"port\":443"));
        assert!(text.contains("\"reason\":\"not on allowlist\""));
        assert!(!text.contains('\n') || text.matches('\n').count() == 1);
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let events = captured.0.lock().expect("captured");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].session_id, Some(SessionId::new("01SESSION")));
        assert_eq!(events[0].command_id.as_deref(), Some("call-9"));
        assert_eq!(events[0].host, "evil\"host\n");
        assert_eq!(events[0].port, 443);
        assert_eq!(events[0].reason, "not on allowlist");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broker_denies_and_audits_a_host_off_the_allowlist() {
        let dir =
            std::env::temp_dir().join(format!("servo-macos-broker-deny-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let audit = dir.join("denials.jsonl");
        let broker = start(
            policy(NetworkMode::Allowlist, &["example.com"], &[]),
            Some(audit.clone()),
        );
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        let header = auth(&broker);
        client
            .write_all(
                format!(
                    "GET http://denied.test/secret?token=1 HTTP/1.1\r\nHost: denied.test\r\n{header}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
        // The broker thread records the audit line before rejecting; give the
        // file a moment if the client read won the race.
        let mut text = String::new();
        for _ in 0..50 {
            text = std::fs::read_to_string(&audit).unwrap_or_default();
            if !text.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            text.contains("\"event\":\"sandbox.network.denied\""),
            "{text}"
        );
        assert!(text.contains("\"host\":\"denied.test\""), "{text}");
        assert!(text.contains("\"port\":80"), "{text}");
        assert!(text.contains("\"reason\":\"not on allowlist\""), "{text}");
        // The request path and query are never logged.
        assert!(
            !text.contains("secret") && !text.contains("token"),
            "{text}"
        );
        broker.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broker_forwards_an_allowed_plain_http_request() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let upstream_port = upstream.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut connection, _) = upstream.accept().expect("accept");
            let mut request = [0_u8; 4096];
            let n = connection.read(&mut request).expect("read request");
            let request = String::from_utf8_lossy(&request[..n]).to_string();
            assert!(request.starts_with("GET /hello HTTP/1.1\r\n"), "{request}");
            assert!(
                !request.to_ascii_lowercase().contains("proxy-authorization"),
                "{request}"
            );
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .expect("write response");
        });
        let rule = format!("localhost:{upstream_port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        let header = auth(&broker);
        client
            .write_all(
                format!(
                    "GET http://localhost:{upstream_port}/hello HTTP/1.1\r\nHost: localhost:{upstream_port}\r\n{header}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        broker.stop();
        server.join().expect("upstream thread");
    }

    #[test]
    fn broker_denial_reason_prefers_deny_rules() {
        let policy = policy(NetworkMode::Open, &[], &["*.blocked.test"]);
        let broker = start(policy, None);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        let header = auth(&broker);
        client
            .write_all(
                format!("CONNECT api.blocked.test:443 HTTP/1.1\r\nHost: api.blocked.test:443\r\n{header}\r\n\r\n")
                    .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
        broker.stop();
    }

    #[test]
    fn broker_requires_its_ephemeral_credential_and_drops_it_on_stop() {
        let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
        for request in [
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n",
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\nProxy-Authorization: Basic d3Jvbmc=\r\n\r\n",
        ] {
            let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
            client.write_all(request.as_bytes()).expect("write");
            let mut response = String::new();
            client.read_to_string(&mut response).expect("read");
            assert!(
                response.starts_with("HTTP/1.1 407 Proxy Authentication Required"),
                "{response}"
            );
        }
        let header = auth(&broker);
        assert_eq!(broker.credentials.lock().expect("credentials").len(), 1);
        broker.stop();
        assert!(broker.credentials.lock().expect("credentials").is_empty());
        // A credential minted before stop is gone, not merely idle.
        assert!(!header.is_empty());
    }

    #[test]
    fn json_string_escapes_backslashes_and_control_characters() {
        assert_eq!(json_string("a\\b\r\n\u{1}"), "\"a\\\\b   \"");
    }

    fn executor_with_broker() -> MacosExecutor {
        let network = policy(NetworkMode::Allowlist, &["example.com"], &[]);
        let broker =
            Arc::new(Broker::start(network.clone(), None, None, None).expect("broker starts"));
        let port = broker.port;
        MacosExecutor {
            inner: ProcessExecutor::new(
                EXECUTOR_ID,
                ExecutorInfo::new(
                    true,
                    "macOS seatbelt: workspace, session, and temp writes only",
                ),
            ),
            profile: Profile {
                writable: vec![PathBuf::from("/work")],
                protected: Vec::new(),
                own_session: None,
                policy: network,
                broker_port: Some(port),
            },
            broker: Some(broker),
        }
    }

    #[test]
    fn executor_reports_its_identity_posture_and_reaps_a_missing_guard() {
        let executor = executor_with_broker();
        assert_eq!(executor.id(), "macos");
        assert!(executor.info().sandboxed);
        let posture = executor.posture();
        assert!(posture.sandboxed);
        assert_eq!(posture.executor, "macos");
        assert_eq!(posture.network.mode, NetworkMode::Allowlist);
        assert!(posture.egress_broker.is_some());
        assert_eq!(posture.writable_paths, vec![PathBuf::from("/work")]);
        assert!(format!("{executor:?}").contains("MacosExecutor"));
        assert!(format!("{:?}", executor.broker.as_ref().expect("broker")).contains("Broker"));
        let missing =
            std::env::temp_dir().join(format!("servo-missing-guard-{}", std::process::id()));
        let _ = std::fs::remove_file(&missing);
        let reaped = executor.reap(&missing).expect("reap missing guard");
        assert!(matches!(reaped, servo_agent_sdk::Reaped::Gone));
        drop(executor);
    }

    #[tokio::test]
    async fn executor_spawn_injects_proxy_environment_and_wraps_the_command() {
        let executor = executor_with_broker();
        let socket_dir =
            std::env::temp_dir().join(format!("servo-macos-socket-{}", std::process::id()));
        std::fs::create_dir_all(&socket_dir).expect("socket dir");
        let mut spec = SpawnSpec::new("/nonexistent-servo-test-binary", &socket_dir);
        spec.command_id = Some("call-7".to_owned());
        spec.env = vec![
            ("HTTP_PROXY".to_owned(), "http://old".to_owned()),
            ("No_Proxy".to_owned(), "*".to_owned()),
            ("KEEP".to_owned(), "1".to_owned()),
            (
                "SERVO_SOCKET".to_owned(),
                socket_dir.join("socket").to_string_lossy().into_owned(),
            ),
        ];
        match executor.spawn(spec) {
            Ok(mut child) => {
                let _ = child.wait().await;
            }
            Err(error) => {
                let message = error.to_string();
                assert!(
                    message.contains("sandbox-exec") || message.contains("nonexistent"),
                    "{message}"
                );
            }
        }
        assert_eq!(
            executor
                .broker
                .as_ref()
                .expect("broker")
                .credentials
                .lock()
                .expect("credentials")
                .len(),
            1
        );
        drop(executor);
        let _ = std::fs::remove_dir_all(&socket_dir);
    }

    #[test]
    fn broker_rejects_malformed_and_oversized_requests() {
        let broker = start(policy(NetworkMode::Open, &[], &[]), None);
        let header = auth(&broker);

        // An empty connection closes before a request arrives.
        let client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        drop(client);

        for (request, expected) in [
            ("GARBAGE\r\n\r\n".to_owned(), "HTTP/1.1 400 Bad Request"),
            (
                format!("GET / HTTP/1.1\r\n{header}\r\n\r\n"),
                "HTTP/1.1 400 Bad Request",
            ),
            (
                format!("CONNECT :443 HTTP/1.1\r\n{header}\r\n\r\n"),
                "HTTP/1.1 400 Bad Request",
            ),
        ] {
            let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("timeout");
            client.write_all(request.as_bytes()).expect("write");
            let mut response = String::new();
            client.read_to_string(&mut response).expect("read");
            assert!(response.starts_with(expected), "{response}");
        }

        // One byte past the 32 KiB limit, so the broker consumes exactly what
        // was sent and closes without an unread buffer to trigger a reset.
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client.write_all(&vec![b'A'; 32 * 1024 + 1]).expect("write");
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(
            response.starts_with("HTTP/1.1 431 Request Header Fields Too Large"),
            "{response}"
        );
        broker.stop();
    }

    #[test]
    fn broker_answers_bad_gateway_when_the_upstream_refuses() {
        let probe = TcpListener::bind(("127.0.0.1", 0)).expect("probe");
        let port = probe.local_addr().expect("addr").port();
        drop(probe);
        let rule = format!("127.0.0.1:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .write_all(
                format!(
                    "GET http://127.0.0.1:{port}/x HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{header}\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(
            response.starts_with("HTTP/1.1 502 Bad Gateway"),
            "{response}"
        );
        broker.stop();
    }

    #[test]
    fn broker_tunnels_connect_and_forwards_relative_targets_with_a_body() {
        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let port = upstream.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            {
                let (mut connection, _) = upstream.accept().expect("accept tunnel");
                let mut echo = [0_u8; 4];
                connection.read_exact(&mut echo).expect("tunnel read");
                connection.write_all(&echo).expect("tunnel write");
            }
            let (mut connection, _) = upstream.accept().expect("accept relative");
            connection
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("timeout");
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"BODY") {
                match connection.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => request.extend_from_slice(&buffer[..n]),
                    Err(_) => break,
                }
            }
            let text = String::from_utf8_lossy(&request).to_string();
            assert!(text.starts_with("GET /hello HTTP/1.1\r\n"), "{text}");
            assert!(
                !text.to_ascii_lowercase().contains("proxy-connection"),
                "{text}"
            );
            assert!(
                !text.to_ascii_lowercase().contains("proxy-authorization"),
                "{text}"
            );
            assert!(text.ends_with("BODY"), "{text}");
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .expect("write response");
        });
        let rule = format!("127.0.0.1:{port}");
        let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
        let header = auth(&broker);

        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .write_all(
                format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{header}\r\n\r\n")
                    .as_bytes(),
            )
            .expect("write");
        let mut established = [0_u8; 512];
        let n = client.read(&mut established).expect("read established");
        let established = String::from_utf8_lossy(&established[..n]).to_string();
        assert!(
            established.starts_with("HTTP/1.1 200 Connection Established"),
            "{established}"
        );
        client.write_all(b"ping").expect("tunnel payload");
        let mut echoed = [0_u8; 4];
        client.read_exact(&mut echoed).expect("echo");
        assert_eq!(&echoed, b"ping");
        drop(client);

        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .write_all(
                format!(
                    "GET /hello HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nProxy-Connection: keep-alive\r\n{header}\r\n\r\nBODY"
                )
                .as_bytes(),
            )
            .expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        broker.stop();
        server.join().expect("upstream thread");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn factory_is_available_on_macos() {
        assert!(MacosExecutorFactory.availability().is_ok());
        assert_eq!(MacosExecutorFactory.id(), "macos");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn factory_reports_off_macos() {
        assert!(MacosExecutorFactory.availability().is_err());
    }
    #[cfg(target_os = "macos")]
    fn scratch(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!(
            ".servo-macos-{name}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[cfg(target_os = "macos")]
    async fn run(
        executor: &Arc<dyn Executor>,
        cwd: &Path,
        program: &str,
        args: &[&str],
        env: Vec<(String, String)>,
    ) -> (servo_agent_sdk::ExitStatus, String) {
        use tokio::io::AsyncReadExt as _;
        let mut spec = SpawnSpec::new(program, cwd);
        spec.args = args.iter().map(|arg| (*arg).to_owned()).collect();
        spec.env = env;
        let mut child = executor.spawn(spec).expect("spawn");
        let mut output = String::new();
        child
            .output()
            .read_to_string(&mut output)
            .await
            .expect("read output");
        let status = child.wait().await.expect("wait");
        (status, output)
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_enforces_workspace_writes_and_protected_reads() {
        let root = scratch("enforce");
        let workspace = root.join("workspace");
        let home = root.join("home");
        let sessions = home.join(".servo/sessions");
        let session = sessions.join("mine");
        let other_session = sessions.join("other");
        let ssh = home.join(".ssh");
        for dir in [&workspace, &session, &other_session, &ssh] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        std::fs::write(session.join("note.txt"), "session note").expect("session file");
        std::fs::write(other_session.join("secret.txt"), "other secret").expect("other file");
        std::fs::write(ssh.join("id_rsa"), "private key").expect("ssh file");

        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: Some(session.clone()),
                session_id: None,
                home: Some(home.clone()),
                temp_dir: std::env::temp_dir(),
                policy: NetworkPolicy::default(),
                audit_path: None,
                audit: None,
            })
            .expect("executor");
        let posture = executor.posture();
        assert!(posture.sandboxed);
        assert!(
            posture
                .writable_paths
                .contains(&std::fs::canonicalize(&workspace).expect("canonical"))
        );
        assert!(
            posture
                .protected_paths
                .contains(&std::fs::canonicalize(&ssh).expect("canonical"))
        );
        assert!(
            posture
                .protected_paths
                .contains(&std::fs::canonicalize(&sessions).expect("canonical"))
        );
        assert_eq!(posture.network.mode, NetworkMode::Off);
        assert!(posture.egress_broker.is_none());
        assert!(
            posture.hosted_boundary_outside_containment,
            "hosted commands run in the session process, outside the sandbox"
        );

        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &["-c", "echo hello > out.txt && cat out.txt"],
            Vec::new(),
        )
        .await;
        assert!(status.success(), "{output}");
        assert_eq!(output, "hello\n");

        let outside = home.join("plain.txt");
        let (status, _output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &["-c", &format!("echo no > {}", outside.display())],
            Vec::new(),
        )
        .await;
        assert!(
            !status.success(),
            "write outside writable paths should be denied"
        );
        assert!(!outside.exists());

        let (status, _output) = run(
            &executor,
            &workspace,
            "/bin/cat",
            &[&ssh.join("id_rsa").to_string_lossy()],
            Vec::new(),
        )
        .await;
        assert!(!status.success(), "protected read should be denied");

        let (status, output) = run(
            &executor,
            &workspace,
            "/bin/cat",
            &[&session.join("note.txt").to_string_lossy()],
            Vec::new(),
        )
        .await;
        assert!(status.success(), "{output}");
        assert_eq!(output, "session note");

        let (status, _output) = run(
            &executor,
            &workspace,
            "/bin/cat",
            &[&other_session.join("secret.txt").to_string_lossy()],
            Vec::new(),
        )
        .await;
        assert!(!status.success(), "another session should stay protected");

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        let port = listener.local_addr().expect("addr").port();
        let (status, _output) = run(
            &executor,
            &workspace,
            "/usr/bin/curl",
            &[
                "--noproxy",
                "*",
                "--max-time",
                "2",
                "-sS",
                &format!("http://127.0.0.1:{port}/"),
            ],
            Vec::new(),
        )
        .await;
        assert!(
            !status.success(),
            "network off should deny a loopback request"
        );
        drop(listener);
        drop(executor);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn sandbox_exec_routes_allowlisted_egress_through_the_broker_and_audits_denials() {
        let root = scratch("broker");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace");
        let audit_path = root.join("network-denials.jsonl");

        let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
        let upstream_port = upstream.local_addr().expect("addr").port();
        upstream.set_nonblocking(true).expect("nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let stop_thread = Arc::clone(&stop);
        let accepted_thread = Arc::clone(&accepted);
        let server = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match upstream.accept() {
                    Ok((mut connection, _)) => {
                        accepted_thread.fetch_add(1, Ordering::SeqCst);
                        connection
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .expect("timeout");
                        let mut request = [0_u8; 4096];
                        let n = connection.read(&mut request).expect("read request");
                        let request = String::from_utf8_lossy(&request[..n]).to_string();
                        assert!(request.starts_with("GET /hello HTTP/1.1\r\n"), "{request}");
                        connection
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                            )
                            .expect("write response");
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            }
        });

        let allow_rule = format!("127.0.0.1:{upstream_port}");
        let policy = policy(NetworkMode::Allowlist, &[&allow_rule], &[]);
        let executor = MacosExecutorFactory
            .create(&ExecutorContext {
                workspace: workspace.clone(),
                session_dir: None,
                session_id: None,
                home: None,
                temp_dir: std::env::temp_dir(),
                policy,
                audit_path: Some(audit_path.clone()),
                audit: None,
            })
            .expect("executor");
        let posture = executor.posture();
        let broker = posture.egress_broker.expect("broker address");
        assert_eq!(posture.network.mode, NetworkMode::Allowlist);
        assert_eq!(
            posture.network.allow,
            vec![HostPort::parse(&allow_rule).expect("rule")]
        );

        let (status, env_output) =
            run(&executor, &workspace, "/usr/bin/env", &[], Vec::new()).await;
        assert!(status.success(), "{env_output}");
        assert!(
            env_output.contains("HTTP_PROXY=http://servo:"),
            "{env_output}"
        );
        assert!(
            env_output.contains(&format!("@127.0.0.1:{}", broker.split(':').nth(1).unwrap())),
            "{env_output}"
        );
        assert!(
            !env_output.contains(&format!("HTTP_PROXY=http://{broker}\n")),
            "{env_output}"
        );
        assert!(
            env_output.contains("NO_PROXY=localhost,127.0.0.1,::1"),
            "{env_output}"
        );

        let (status, output) = run(
            &executor,
            &workspace,
            "/usr/bin/curl",
            &[
                "--noproxy",
                "",
                "--max-time",
                "3",
                "-sS",
                &format!("http://127.0.0.1:{upstream_port}/hello"),
            ],
            Vec::new(),
        )
        .await;
        assert!(
            status.success(),
            "allowed request through broker failed: {output}"
        );
        assert_eq!(output, "ok");
        assert_eq!(accepted.load(Ordering::SeqCst), 1);

        let (status, _output) = run(
            &executor,
            &workspace,
            "/usr/bin/curl",
            &[
                "--noproxy",
                "*",
                "--max-time",
                "2",
                "-sS",
                &format!("http://127.0.0.1:{upstream_port}/direct"),
            ],
            Vec::new(),
        )
        .await;
        assert!(!status.success(), "direct egress should be denied");
        assert_eq!(
            accepted.load(Ordering::SeqCst),
            1,
            "direct request bypassed the broker"
        );

        let (status, output) = run(
            &executor,
            &workspace,
            "/usr/bin/curl",
            &[
                "--noproxy",
                "",
                "--max-time",
                "3",
                "-sS",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "http://denied.test/secret?token=1",
            ],
            Vec::new(),
        )
        .await;
        assert!(
            status.success(),
            "broker refusal should still answer HTTP: {output}"
        );
        assert_eq!(output, "403");
        let text = std::fs::read_to_string(&audit_path).expect("audit file");
        assert!(text.contains("\"host\":\"denied.test\""), "{text}");
        assert!(text.contains("\"port\":80"), "{text}");
        assert!(
            !text.contains("secret") && !text.contains("token"),
            "{text}"
        );

        stop.store(true, Ordering::SeqCst);
        server.join().expect("upstream thread");
        drop(executor);
        let _ = std::fs::remove_dir_all(&root);
    }
}

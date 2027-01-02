use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs as _};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
#[cfg(target_os = "macos")]
use servo_agent_plugin_sdk::ReadScope;
use servo_agent_plugin_sdk::{
    HostPort, NetworkDenial, NetworkMode, NetworkPolicy, SessionId, TextRedactor,
};

use super::*;
use crate::audit::{Audit, FILE_LIMIT, earlier, json_string};
use crate::broker::REFUSALS_PER_CREDENTIAL;
use crate::broker::request::format_host_header;
use crate::broker::server::{
    AcceptState, Connections, Handlers, MAX_ACTIVE_HANDLERS, accept_loop_with,
};
use crate::broker::upstream::{Resolver, dial_candidates, relay_tunnel, resolved_denial_reason};
use crate::denials::REFUSALS_DROPPED;
use crate::grant::{PROXY_DENIED, PROXY_REFUSAL};
use crate::layout::{any_case, git_write_patterns, project_file_pattern};
use crate::profile::{MACH_SERVICES, TRUST_SERVICES};

fn policy(mode: NetworkMode, allow: &[&str], deny: &[&str]) -> NetworkPolicy {
    NetworkPolicy::default()
        .with_mode(mode)
        .with_allow(
            allow
                .iter()
                .map(|rule| HostPort::parse(rule).expect("test rule"))
                .collect(),
        )
        .with_deny(
            deny.iter()
                .map(|rule| HostPort::parse(rule).expect("test rule"))
                .collect(),
        )
}

fn profile(policy: NetworkPolicy, broker_port: Option<u16>) -> String {
    Profile {
        layout: Layout {
            writable: vec![PathBuf::from("/work")],
            protected: vec![PathBuf::from("/home/me/.ssh")],
            read_deny: Vec::new(),
            readable: Vec::new(),
            readable_locks: Vec::new(),
            ssh: None,
            passages: crate::passages::Passages::default(),
            here_documents: None,
            caches: crate::caches::Caches::default(),
            own_session: None,
            redirected: None,
            own_folder: None,
            opened: Vec::new(),
            plugin_caches: None,
            scratch: Vec::new(),
            write_denied: Vec::new(),
            write_denied_entries: Vec::new(),
            write_denied_patterns: Vec::new(),
            locks: Vec::new(),
            only: None,
        },
        policy,
        broker_port,
    }
    .render(
        Some("/home/me/.servo/sessions/s/socket"),
        "servo-t-0",
        None,
        Own::default(),
    )
}

fn start(policy: NetworkPolicy, audit_path: Option<PathBuf>) -> Broker {
    Broker::start(policy, audit_path, None, None, None).expect("broker starts")
}

fn auth(broker: &Broker) -> String {
    let token = broker
        .credential(Some("call-1"), Vec::new())
        .expect("credential");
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
    assert!(rendered.contains("(deny default (with message \"servo-t-0\"))"));
    assert!(rendered.contains("(allow network-outbound (remote ip \"localhost:4321\"))"));
    assert!(!rendered.contains("127.0.0.1:4321"));
    assert!(rendered.contains("(remote unix-socket (path \"/home/me/.servo/sessions/s/socket\"))"));
    assert!(rendered.contains("(allow file-write* (subpath \"/work\"))"));
    assert!(
        rendered
            .contains("(deny file-read* (subpath \"/home/me/.ssh\") (with message \"servo-t-0\"))")
    );
    assert!(rendered.starts_with("(version 1)"));
}

#[test]
fn profile_allows_only_the_services_commands_need_and_none_that_acts_for_them() {
    let rendered = profile(policy(NetworkMode::Off, &[], &[]), None);
    assert!(rendered.contains("(allow mach-lookup\n"), "{rendered}");
    assert!(!rendered.contains("(allow mach-lookup)\n"), "{rendered}");
    for service in MACH_SERVICES {
        assert!(
            rendered.contains(&format!("(global-name \"{service}\")")),
            "{service} missing from profile:\n{rendered}"
        );
    }
    for forbidden in [
        "com.apple.pasteboard.1",
        "com.apple.securityd",
        "com.apple.SecurityServer",
        "com.apple.coreservices.appleevents",
        "com.apple.coreservices.launchservicesd",
        "appleevent-send",
    ] {
        assert!(!rendered.contains(forbidden), "{rendered}");
    }
    // They can reach the network for a command, so only one that has it may ask them.
    let open = profile(policy(NetworkMode::Open, &[], &[]), None);
    let listed = profile(policy(NetworkMode::Allowlist, &["a.test"], &[]), Some(4242));
    for service in TRUST_SERVICES {
        assert!(open.contains(service), "{open}");
        assert!(!rendered.contains(service) && !listed.contains(service));
    }
}

#[test]
fn a_granted_path_is_allowed_before_the_protections_that_override_it() {
    let grant = Capabilities::new(vec!["/home/me".to_owned()], Some(NetworkGrant::Open));
    let layout = Profile {
        layout: Layout {
            writable: vec![PathBuf::from("/work")],
            protected: vec![PathBuf::from("/home/me/.ssh")],
            read_deny: Vec::new(),
            readable: Vec::new(),
            readable_locks: Vec::new(),
            ssh: None,
            passages: crate::passages::Passages::default(),
            here_documents: None,
            caches: crate::caches::Caches::default(),
            own_session: None,
            redirected: None,
            own_folder: None,
            opened: Vec::new(),
            plugin_caches: None,
            scratch: Vec::new(),
            write_denied: Vec::new(),
            write_denied_entries: Vec::new(),
            write_denied_patterns: Vec::new(),
            locks: Vec::new(),
            only: None,
        },
        policy: policy(NetworkMode::Off, &[], &[]),
        broker_port: None,
    };

    let rendered = layout.render(None, "servo-t-0", Some(&grant), Own::default());

    let allow = rendered
        .find("(allow file-write* (subpath \"/home/me\"))")
        .expect("granted path");
    let deny = rendered
        .find("(deny file-write* (subpath \"/home/me/.ssh\")")
        .expect("protection");
    assert!(allow < deny, "{rendered}");
    assert!(rendered.contains("(allow network-outbound (remote ip))"));
    assert!(rendered.contains("mDNSResponder"));
    assert!(
        !layout
            .render(None, "servo-t-0", None, Own::default())
            .contains("mDNSResponder")
    );
}

#[test]
fn profile_network_modes_render_off_and_open_without_a_broker_rule() {
    let off = profile(policy(NetworkMode::Off, &[], &[]), None);
    assert!(!off.contains("localhost"));
    assert!(!off.contains("(allow network*"));
    assert!(off.contains("(remote unix-socket (path \"/home/me/.servo/sessions/s/socket\"))"));
    let open = profile(policy(NetworkMode::Open, &[], &[]), None);
    assert!(!open.contains("(allow network*)"));
    assert!(open.contains("(allow network-outbound (remote ip))"));
    assert!(open.contains("(allow network-inbound (local ip))"));
    assert!(!open.contains("localhost:"));
    assert!(open.contains(
        "(allow network-outbound (remote unix-socket (path \"/home/me/.servo/sessions/s/socket\")))"
    ));
}

#[test]
fn profile_quotes_paths_with_spaces_and_quotes() {
    let rendered = Profile {
        layout: Layout {
            writable: vec![PathBuf::from("/tmp/a \"b\" \\ c")],
            protected: Vec::new(),
            read_deny: Vec::new(),
            readable: Vec::new(),
            readable_locks: Vec::new(),
            ssh: None,
            passages: crate::passages::Passages::default(),
            here_documents: None,
            caches: crate::caches::Caches::default(),
            own_session: None,
            redirected: None,
            own_folder: None,
            opened: Vec::new(),
            plugin_caches: None,
            scratch: Vec::new(),
            write_denied: Vec::new(),
            write_denied_entries: Vec::new(),
            write_denied_patterns: Vec::new(),
            locks: Vec::new(),
            only: None,
        },
        policy: NetworkPolicy::default(),
        broker_port: None,
    }
    .render(None, "servo-t-0", None, Own::default());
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
        redactor: None,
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

/// One plain-HTTP request through the broker under `token`, answered with its
/// status line.
fn through(broker: &Broker, token: &str, host: &str) -> String {
    let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    let header = format!(
        "Proxy-Authorization: Basic {}",
        BASE64.encode(format!("servo:{token}"))
    );
    client
            .write_all(
                format!(
                    "GET http://{host}/ HTTP/1.1\r\nHost: {host}\r\n{header}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
    let mut response = String::new();
    client.read_to_string(&mut response).expect("read");
    response.lines().next().unwrap_or_default().to_owned()
}

#[test]
fn a_spawns_refusals_are_bounded_and_say_so_past_the_bound() {
    let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
    let token = broker
        .credential(Some("call-1"), Vec::new())
        .expect("token");

    for _ in 0..2 {
        assert!(through(&broker, &token, "repeated.test").contains("403"));
    }
    let kept = broker.refusals(&token);
    assert_eq!(kept, vec![Denial::new(PROXY_REFUSAL, "repeated.test:80")]);

    for n in 0..(REFUSALS_PER_CREDENTIAL + 8) {
        through(&broker, &token, &format!("host{n}.test"));
    }
    let kept = broker.refusals(&token);
    assert_eq!(kept.len(), REFUSALS_PER_CREDENTIAL + 1, "{kept:?}");
    assert_eq!(kept.last(), Some(&Denial::new(REFUSALS_DROPPED, "")));
    assert!(broker.refusals(&token).is_empty(), "asking empties it");
}

#[test]
fn an_allowlisted_host_that_resolves_to_a_denied_address_is_denied_not_merely_refused() {
    let broker = start(
        policy(NetworkMode::Allowlist, &["localhost"], &["127.0.0.1"]),
        None,
    );
    let token = broker
        .credential(Some("call-1"), Vec::new())
        .expect("token");

    assert!(through(&broker, &token, "localhost").contains("403"));

    assert_eq!(
        broker.refusals(&token),
        vec![Denial::new(PROXY_DENIED, "localhost:80")]
    );
}

#[test]
fn a_host_off_the_allowlist_is_refused_without_resolving_it() {
    let resolved = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&resolved);
    let resolver = Resolver(Arc::new(move |host, port| {
        counter.fetch_add(1, Ordering::SeqCst);
        (host, port).to_socket_addrs().map(Iterator::collect)
    }));
    let broker = Broker::start_with(
        policy(NetworkMode::Allowlist, &[], &["127.0.0.1"]),
        None,
        None,
        None,
        None,
        resolver,
    )
    .expect("broker starts");
    let token = broker
        .credential(Some("call-1"), Vec::new())
        .expect("token");

    for host in ["localhost", "never-resolves.invalid"] {
        assert!(through(&broker, &token, host).contains("403"), "{host}");
        assert_eq!(
            broker.refusals(&token),
            vec![Denial::new(PROXY_REFUSAL, format!("{host}:80"))],
            "{host}"
        );
    }
    assert_eq!(
        resolved.load(Ordering::SeqCst),
        0,
        "refused names are not resolved"
    );
}

#[test]
fn broker_denies_and_audits_a_host_off_the_allowlist() {
    let dir = std::env::temp_dir().join(format!("servo-macos-broker-deny-{}", std::process::id()));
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
    let policy = policy(NetworkMode::Allowlist, &[], &["*.blocked.test"]);
    let captured = Arc::new(Captured::default());
    let broker =
        Broker::start(policy, None, Some(captured.clone()), None, None).expect("broker starts");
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
    let events = captured.0.lock().expect("captured");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].host, "api.blocked.test");
    assert_eq!(events[0].port, 443);
    assert_eq!(events[0].reason, "deny rule");
    drop(events);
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
        Arc::new(Broker::start(network.clone(), None, None, None, None).expect("broker starts"));
    let port = broker.port;
    MacosExecutor {
        inner: ProcessExecutor::new(
            EXECUTOR_ID,
            ExecutorInfo::new(
                true,
                "macOS seatbelt: workspace, scratch, and linked history writes only",
            ),
        ),
        profile: Profile {
            layout: Layout {
                writable: vec![PathBuf::from("/work")],
                protected: Vec::new(),
                read_deny: Vec::new(),
                readable: Vec::new(),
                readable_locks: Vec::new(),
                ssh: None,
                passages: crate::passages::Passages::default(),
                here_documents: None,
                caches: crate::caches::Caches::default(),
                own_session: None,
                redirected: None,
                own_folder: None,
                opened: Vec::new(),
                plugin_caches: None,
                scratch: Vec::new(),
                write_denied: Vec::new(),
                write_denied_entries: Vec::new(),
                write_denied_patterns: Vec::new(),
                locks: Vec::new(),
                only: None,
            },
            policy: network,
            broker_port: Some(port),
        },
        files: FileRules::default(),
        broker: Some(broker),
        read_only: false,
        home: None,
        servo_home: None,
        watcher: Arc::new(watcher(None).expect("watcher")),
        reads_denials: true,
        grants: AtomicU32::new(0),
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
    let missing = std::env::temp_dir().join(format!("servo-missing-guard-{}", std::process::id()));
    let _ = std::fs::remove_file(&missing);
    let reaped = executor.reap(&missing).expect("reap missing guard");
    assert!(matches!(reaped, servo_agent_plugin_sdk::Reaped::Gone));
    drop(executor);
}

#[test]
fn a_command_that_does_not_start_leaves_no_credential() {
    let executor = executor_with_broker();
    let spec = SpawnSpec::new("/bin/true", "/")
        .with_own_state(Some(PathBuf::from("/not/a/folder/of/a/plugin")));
    assert!(executor.spawn(spec).is_err());
    let broker = executor.broker.as_ref().expect("broker");
    assert!(broker.credentials.lock().expect("credentials").is_empty());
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
        0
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
        assert!(text.contains("Content-Length: 4\r\n"), "{text}");
        assert!(
            !text.to_ascii_lowercase().contains("proxy-connection"),
            "{text}"
        );
        assert!(
            !text.to_ascii_lowercase().contains("proxy-authorization"),
            "{text}"
        );
        assert!(text.ends_with("\r\n\r\nBODY"), "{text}");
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
            format!(
                "CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{header}\r\n\r\n"
            )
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
                    "GET /hello HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nProxy-Connection: keep-alive\r\n{header}\r\nContent-Length: 4\r\n\r\nBODY"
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
async fn run(
    executor: &Arc<dyn Executor>,
    cwd: &Path,
    program: &str,
    args: &[&str],
    env: Vec<(String, String)>,
) -> (servo_agent_plugin_sdk::ExitStatus, String) {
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
async fn run_granted(
    executor: &Arc<dyn Executor>,
    cwd: &Path,
    command: &str,
    grant: Option<Grant>,
) -> (servo_agent_plugin_sdk::ExitStatus, Vec<Denial>) {
    use tokio::io::AsyncReadExt as _;
    let mut spec = SpawnSpec::new("/bin/sh", cwd);
    spec.args = vec!["-c".to_owned(), command.to_owned()];
    spec.grant = grant;
    let mut child = executor.spawn(spec).expect("spawn");
    let mut output = String::new();
    child
        .output()
        .read_to_string(&mut output)
        .await
        .expect("read output");
    let status = child.wait().await.expect("wait");
    let denials = child.denials().await;
    (status, denials)
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_protected_file_cannot_be_hard_linked_into_a_readable_path() {
    let root = home_scratch("hardlink");
    let home = root.path().join("home");
    let workspace = root.path().join("workspace");
    let ssh = home.join(".ssh");
    for dir in [&workspace, &ssh] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    let key = ssh.join("id_ed25519");
    std::fs::write(&key, "private key").expect("key");
    let executor = executor_in(root.path(), &workspace);
    let target = workspace.join("link");

    let command = format!(
        "ln {} {} && cat {}",
        key.display(),
        target.display(),
        target.display()
    );
    let (status, output) = run(
        &executor,
        &workspace,
        "/bin/sh",
        &["-c", &command],
        Vec::new(),
    )
    .await;

    assert!(!status.success(), "{output}");
    assert!(!target.exists(), "hard link was created");
    assert!(!output.contains("private key"));
}

/// `clonefileat(2)` itself, because `cp -c -R` clones file by file and so never
/// asks about a folder.
#[cfg(target_os = "macos")]
const CLONE: &str =
    "/usr/bin/perl -e 'exit(syscall(462, -2, $ARGV[0], -2, $ARGV[1], 0) == 0 ? 0 : 1)'";

/// A home and a workspace of the test's own, holding a built-in protected
/// folder and what `read_deny` names outside and inside the workspace.
#[cfg(target_os = "macos")]
struct Secrets {
    _dir: tempfile::TempDir,
    home: PathBuf,
    workspace: PathBuf,
    executor: Arc<dyn Executor>,
}

#[cfg(target_os = "macos")]
impl Secrets {
    fn new(name: &str) -> Self {
        let dir = home_scratch(name);
        let root = std::fs::canonicalize(dir.path()).expect("canonical");
        let (home, workspace) = (root.join("home"), root.join("work"));
        for (path, text) in [
            (home.join("Library/Keychains/login.db"), "secret"),
            (home.join("Library/open/note"), "ordinary"),
            (home.join(".config/gh/hosts.yml"), "secret"),
            (home.join(".config/open/note"), "ordinary"),
            (workspace.join("nested/private/token"), "secret"),
            (workspace.join("nested/env"), "secret"),
            (workspace.join("nested/open/note"), "ordinary"),
        ] {
            std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            std::fs::write(path, text).expect("file");
        }
        let executor = MacosExecutorFactory
            .create(
                &ExecutorContext::new(
                    workspace.clone(),
                    Some(home.clone()),
                    Some(home.join(".servo")),
                    None,
                    std::env::temp_dir(),
                )
                .with_read_deny(vec![
                    home.join(".config/gh"),
                    workspace.join("nested/private"),
                    workspace.join("nested/env"),
                ]),
            )
            .expect("executor");
        Self {
            _dir: dir,
            home,
            workspace,
            executor,
        }
    }

    /// Clone `source` into the workspace, with `granted` writable too, and say
    /// whether that made a copy.
    async fn clones(&self, source: &Path, granted: Option<&Path>) -> (bool, Vec<Denial>) {
        let command = format!("{CLONE} {} copy", shell_quote(source));
        let (status, denials) = run_granted(
            &self.executor,
            &self.workspace,
            &command,
            granted.map(write_grant),
        )
        .await;
        let copy = self.workspace.join("copy");
        let copied = copy.exists();
        assert_eq!(status.success(), copied, "{command}");
        if copied {
            std::fs::remove_dir_all(copy).expect("cleanup");
        }
        (copied, denials)
    }

    async fn assert_not_cloned(&self, folder: &Path) {
        // The same folder, named through the volume that holds it.
        let by_volume = Path::new("/System/Volumes/Data")
            .join(folder.strip_prefix("/").expect("an absolute path"));
        for (source, granted) in [
            (folder, None),
            (folder, Some(folder)),
            (by_volume.as_path(), None),
        ] {
            let (copied, denials) = self.clones(source, granted).await;
            assert!(!copied, "{} was cloned", source.display());
            let refused = Denial::new("file-clone", folder.to_str().expect("utf-8"));
            assert_eq!(denials, vec![refused]);
            assert_eq!(self.executor.grant_for(&denials), None);
        }
    }

    async fn assert_cloned(&self, folder: &Path) {
        let (copied, _) = self.clones(folder, None).await;
        assert!(copied, "{} was not cloned", folder.display());
    }
}

#[cfg(target_os = "macos")]
fn write_grant(path: &Path) -> Grant {
    let path = path.to_str().expect("utf-8").to_owned();
    Grant::Capabilities(Capabilities::new(vec![path], None))
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_folder_holding_a_protected_path_cannot_be_cloned() {
    let secrets = Secrets::new("clone-protected");
    let library = secrets.home.join("Library");

    secrets.assert_not_cloned(&library).await;
    secrets.assert_not_cloned(&secrets.home).await;
    secrets.assert_cloned(&library.join("open")).await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_folder_holding_a_read_denied_path_cannot_be_cloned() {
    let secrets = Secrets::new("clone-read-denied");
    let config = secrets.home.join(".config");
    let nested = secrets.workspace.join("nested");

    secrets.assert_not_cloned(&config).await;
    secrets.assert_not_cloned(&nested).await;
    secrets.assert_cloned(&config.join("open")).await;
    secrets.assert_cloned(&nested.join("open")).await;
}

/// A rule names a path, so what it covers must not take another one, whether it
/// is moved itself or with a folder above it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_read_denied_path_cannot_be_moved_or_linked_to_a_readable_name() {
    let secrets = Secrets::new("move-read-denied");
    let nested = secrets.workspace.join("nested");
    let config = secrets.home.join(".config");
    let moved = secrets.workspace.join("moved");
    let moved_in_config = config.join("moved");
    for (tool, from, to, granted) in [
        ("mv -f", nested.join("env"), &moved, None),
        ("mv -f", nested.join("private/token"), &moved, None),
        ("mv -f", nested.join("private"), &moved, None),
        ("mv -f", nested.clone(), &moved, None),
        ("ln", nested.join("env"), &moved, None),
        ("ln", nested.join("private/token"), &moved, None),
        (
            "mv -f",
            config.join("gh/hosts.yml"),
            &moved_in_config,
            Some(&config),
        ),
        ("mv -f", config.join("gh"), &moved_in_config, Some(&config)),
        (
            "ln",
            config.join("gh/hosts.yml"),
            &moved_in_config,
            Some(&config),
        ),
    ] {
        let command = format!("{tool} {} {}", shell_quote(&from), shell_quote(to));
        let grant = granted.map(|path| write_grant(path));
        let (status, denials) =
            run_granted(&secrets.executor, &secrets.workspace, &command, grant).await;
        assert!(!status.success(), "{command}");
        assert!(from.exists() && !to.exists(), "{command}");
        assert_eq!(secrets.executor.grant_for(&denials), None, "{command}");
    }

    // What is beside it is still ordinary, and it can still be written in place.
    let (ok, output) = shell(
        &secrets.executor,
        &secrets.workspace,
        "echo more >> nested/env && mv -f nested/open nested/renamed && rm -rf nested/renamed",
    )
    .await;
    assert!(ok, "{output}");
}

/// The rules name what a listed path leads to when the session starts, so a link
/// on the way must lead to the same place when the next one does.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_link_to_an_unreadable_path_cannot_be_led_elsewhere() {
    let dir = home_scratch("links");
    // The home folder is the workspace, so a command can write beside each link.
    let home = std::fs::canonicalize(dir.path()).expect("canonical");
    let secrets = [
        "dotfiles/ssh/id",
        "dotfiles/aws/credentials",
        "dotfiles/config/gh/hosts.yml",
        "dotfiles/token",
    ];
    for file in secrets.iter().chain(&["decoy/file", "tools/open"]) {
        let path = home.join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, "secret").expect("file");
    }
    for (link, to) in [
        // A built-in protected path, a chain of two, one in the middle of a
        // path, and one below a folder that could be moved.
        (".ssh", PathBuf::from("dotfiles/ssh")),
        (".aws", home.join("dotfiles/second")),
        ("dotfiles/second", PathBuf::from("aws")),
        (".config", PathBuf::from("dotfiles/config")),
        ("tools/token", PathBuf::from("../dotfiles/token")),
    ] {
        std::os::unix::fs::symlink(to, home.join(link)).expect("link");
    }
    let session = || {
        MacosExecutorFactory
            .create(
                &ExecutorContext::new(
                    home.clone(),
                    Some(home.clone()),
                    Some(home.join(".servo")),
                    None,
                    std::env::temp_dir(),
                )
                .with_read_deny(vec![
                    home.join(".aws"),
                    home.join(".config/gh"),
                    home.join("tools/token"),
                ]),
            )
            .expect("executor")
    };

    let first = session();
    for (link, above) in [
        (".ssh", false),
        (".aws", false),
        ("dotfiles/second", false),
        (".config", false),
        ("tools/token", false),
        ("tools", true),
    ] {
        let mut commands = vec![format!("mv -f {link} moved")];
        if !above {
            commands.push(format!("rm -f {link}"));
            commands.push(format!("ln -sfn {}/decoy {link}", home.display()));
        }
        for command in commands {
            let (status, denials) = run_granted(&first, &home, &command, None).await;
            assert!(!status.success(), "{command}");
            assert_eq!(first.grant_for(&denials), None, "{command}");
        }
    }

    let next = session();
    for secret in secrets {
        let (read, output) = shell(&next, &home, &format!("cat {secret}")).await;
        assert!(!read, "{secret}: {output}");
    }
    // A link on the way does not make what is beside it any less ordinary.
    let (ok, output) = shell(
        &next,
        &home,
        "ln -s decoy other && ln -sfn tools other && rm -f other && \
             echo more >> tools/open && mv -f tools/open tools/renamed",
    )
    .await;
    assert!(ok, "{output}");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_grant_lifts_one_refusal_for_one_spawn_and_no_protection() {
    // Under the home directory, so outside every writable root.
    let dir = home_scratch("grant");
    let root = dir.path().to_path_buf();
    let workspace = root.join("workspace");
    let outside = root.join("outside");
    let home = root.join("home");
    let ssh = home.join(".ssh");
    for dir in [&workspace, &outside, &ssh] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    std::fs::write(ssh.join("id_rsa"), "private key").expect("key");
    let executor = MacosExecutorFactory
        .create(
            &ExecutorContext::new(
                workspace.clone(),
                Some(home.clone()),
                Some(home.join(".servo")),
                None,
                workspace.clone(),
            )
            .with_read_deny(Vec::new()),
        )
        .expect("executor");
    let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
    let target = canonical(&outside).join("a.txt");
    let write = format!("echo yes > {}", target.display());

    let (status, denials) = run_granted(&executor, &workspace, &write, None).await;
    assert!(!status.success());
    assert_eq!(
        denials,
        vec![Denial::new(
            "file-write-create",
            target.to_string_lossy().into_owned()
        )]
    );
    let offered = executor.grant_for(&denials).expect("a narrow grant");
    assert_eq!(
        offered.write,
        vec![canonical(&outside).to_string_lossy().into_owned()]
    );
    assert_eq!(executor.posture().escalation_grants, 0);

    let grant = Some(Grant::Capabilities(offered.clone()));
    let (status, _) = run_granted(&executor, &workspace, &write, grant.clone()).await;
    assert!(status.success());
    assert_eq!(std::fs::read_to_string(&target).expect("written"), "yes\n");
    assert_eq!(executor.posture().escalation_grants, 1);

    // The grant was for that spawn: the next one is confined again.
    std::fs::remove_file(&target).expect("remove");
    let (status, _) = run_granted(&executor, &workspace, &write, None).await;
    assert!(!status.success());
    assert!(!target.exists());

    // A grant that names a protected folder does not lift the protection.
    let key = canonical(&ssh).join("id_rsa");
    let read = format!("cat {}", key.display());
    let wide = Some(Grant::Capabilities(Capabilities::new(
        vec![canonical(&home).to_string_lossy().into_owned()],
        None,
    )));
    let (status, denials) = run_granted(&executor, &workspace, &read, wide).await;
    assert!(!status.success());
    assert_eq!(executor.grant_for(&denials), None);

    let (status, _) = run_granted(&executor, &workspace, &read, Some(Grant::Unsandboxed)).await;
    assert!(status.success());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_command_refused_only_the_terminal_reports_no_refusal() {
    let root = home_scratch("terminal");
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).expect("dir");
    let executor = executor_in(root.path(), &workspace);

    let (status, denials) = run_granted(&executor, &workspace, "echo text > /dev/tty", None).await;

    assert!(!status.success(), "the terminal was written");
    assert_eq!(denials, Vec::new());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_command_reads_no_terminal() {
    let root = home_scratch("terminals");
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).expect("dir");
    let executor = executor_in(root.path(), &workspace);

    // Opening one without the sandbox waits, or says that nothing is configured there.
    let read = "for tty in /dev/ttyp0 /dev/ttys000; do \
                if [ -e \"$tty\" ]; then head -c 1 \"$tty\"; fi; done 2>&1";
    let (_, output) = shell(&executor, &workspace, read).await;
    for line in output.lines() {
        assert!(line.contains("Operation not permitted"), "{output}");
    }
    let (ok, output) = shell(&executor, &workspace, "ls -l /dev/null /dev/tty").await;
    assert!(ok, "{output}");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_granted_folder_cannot_be_used_to_move_a_protection_aside() {
    let dir = home_scratch("rename");
    let root = dir.path().to_path_buf();
    let workspace = root.join("repo/work");
    let home = root.join("home");
    let servo_home = home.join(".servo");
    for dir in [&workspace, &servo_home] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    std::fs::write(servo_home.join("secrets.json"), "secret").expect("secret");
    let executor = MacosExecutorFactory
        .create(
            &ExecutorContext::new(
                workspace.clone(),
                Some(home.clone()),
                Some(servo_home.clone()),
                None,
                workspace.clone(),
            )
            .with_read_deny(Vec::new()),
        )
        .expect("executor");
    let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");

    // Even a grant that names a folder above them cannot rename what holds
    // a protected path or the workspace.
    for (granted, moved) in [(&home, &servo_home), (&root, &root.join("repo"))] {
        let grant = Some(Grant::Capabilities(Capabilities::new(
            vec![canonical(granted).to_string_lossy().into_owned()],
            None,
        )));
        let command = format!(
            "mv {} {}",
            canonical(moved).display(),
            canonical(granted).join("elsewhere").display()
        );
        let (status, _) = run_granted(&executor, &workspace, &command, grant).await;
        assert!(!status.success(), "{command}");
        assert!(moved.exists());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_canary_never_writes_through_a_link_planted_at_its_name() {
    let tag = format!("servo-test-canary-{}", std::process::id());
    let link = std::env::temp_dir().join(&tag);
    let dir = tempfile::tempdir().expect("dir");
    let victim = dir.path().join("victim");
    std::fs::remove_file(&link).ok();
    std::os::unix::fs::symlink(&victim, &link).expect("link");

    emit_canary(&tag);

    std::fs::remove_file(&link).expect("unlink");
    assert!(!victim.exists(), "the canary created {}", victim.display());
}

/// Prints the arguments and environment of the process `$1` as `ps eww` would,
/// which cannot run under a sandbox at all. `$2` is the sysctl: 49 for
/// `KERN_PROCARGS2`, 38 for the older `KERN_PROCARGS`. `sysctl(8)` reaches
/// neither.
#[cfg(target_os = "macos")]
const PROCARGS: &str = r#"/usr/bin/perl -e '
    my $mib = pack("i3", 1, $ARGV[1], $ARGV[0]);
    my $buf = "\0" x 262144;
    my $len = pack("J", length $buf);
    syscall(202, $mib, 3, $buf, $len, 0, 0) == 0 or die "refused: $!\n";
    print substr($buf, 0, unpack("J", $len)) =~ tr/\0/\n/r;
' "$@""#;

// No assertion below prints what was read: it would be this process's own
// environment, with whatever secrets the shell that ran the tests holds.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_command_cannot_read_the_environment_of_a_process_outside_it() {
    let root = home_scratch("outside");
    let executor = executor_in(root.path(), root.path());
    // This test process is outside the sandbox, and is not a system binary,
    // whose environment the kernel hides from everyone.
    let outside = std::process::id().to_string();

    for which in ["49", "38"] {
        let args = ["-c", PROCARGS, "sh", &outside, which];
        let (status, output) = run(&executor, root.path(), "/bin/sh", &args, Vec::new()).await;

        assert!(!status.success(), "sysctl {which} was answered");
        assert!(
            output.starts_with("refused: Operation not permitted"),
            "sysctl {which} was not refused"
        );
    }
}

/// What another command holds, a `!` command's `SERVO_TOKEN` among it, is as
/// far out of reach: each command has a sandbox of its own.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_command_cannot_read_the_environment_of_another_command() {
    use tokio::io::AsyncBufReadExt as _;
    let root = home_scratch("sibling");
    let executor = executor_in(root.path(), root.path());
    let mut spec = SpawnSpec::new("/bin/sh", root.path());
    spec.args = vec!["-c".to_owned(), "echo $$; exec /bin/sleep 30".to_owned()];
    let mut other = executor.spawn(spec).expect("spawn");
    let mut pid = String::new();
    tokio::io::BufReader::new(other.output())
        .read_line(&mut pid)
        .await
        .expect("pid");

    let args = ["-c", PROCARGS, "sh", pid.trim(), "49"];
    let (status, _) = run(&executor, root.path(), "/bin/sh", &args, Vec::new()).await;

    other.signal_group(Signal::Kill).expect("kill");
    other.wait().await.expect("wait");
    assert!(!status.success(), "the other command was read");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_command_reads_the_arguments_of_its_own_processes() {
    let root = home_scratch("own");
    let executor = executor_in(root.path(), root.path());
    let command = format!(
        "/usr/bin/perl -e 'sleep 30' own-process-marker & sleep 1; set -- $! 49; {PROCARGS}; kill $!"
    );

    let args = ["-c", command.as_str()];
    let (_, output) = run(&executor, root.path(), "/bin/sh", &args, Vec::new()).await;

    assert!(output.lines().any(|line| line == "own-process-marker"));
}

/// launchd prints the variables `launchctl setenv` stored, which is where some
/// people keep a key for applications no shell starts.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn launchd_prints_no_domain_to_a_command() {
    let root = home_scratch("launchd");
    let executor = executor_in(root.path(), root.path());

    let args = ["print", "system"];
    let (status, output) = run(&executor, root.path(), "/bin/launchctl", &args, Vec::new()).await;

    assert!(!status.success(), "launchd printed its system domain");
    assert!(output.contains("Operation not permitted"), "{output}");
}

/// Silently, by choice: a rerun would have to be outside the sandbox, and tools
/// look through processes as a matter of course.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_refused_process_lookup_raises_no_question() {
    let root = home_scratch("silent");
    let executor = executor_in(root.path(), root.path());
    let command = format!("set -- {} 49; {PROCARGS}", std::process::id());

    let (status, denials) = run_granted(&executor, root.path(), &command, None).await;

    assert!(!status.success(), "the lookup was answered");
    assert_eq!(denials, Vec::new());
}

/// The state of a session's plugins, with a folder `store` that one of them opens.
fn plugin_state(root: &Path) -> (PathBuf, PathBuf) {
    let session = root.join("home/.servo/sessions/s");
    let store = session.join("plugins/worktree/store");
    for dir in [&store, &session.join("plugins/other/store")] {
        std::fs::create_dir_all(dir).expect("dirs");
    }
    (session, store)
}

/// It is a layer of the user's config, so it can name programs that run outside the
/// sandbox, wherever `SERVO_HOME` and `SERVO_CONFIG` are.
#[test]
fn the_config_that_tools_share_is_protected_before_it_exists() {
    let temp = tempfile::tempdir().expect("temp");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    let shared = root.join("home/.agents/servo.json");
    let layout = Layout::from_context(&ExecutorContext::new(
        root.join("work"),
        Some(root.join("home")),
        Some(root.join("state")),
        Some(root.join("state/other.json")),
        root.join("tmp"),
    ));
    assert!(!shared.exists());
    assert!(layout.write_denied.contains(&shared), "{layout:?}");
    assert!(
        !layout.protected.contains(&shared),
        "{:?}",
        layout.protected
    );
    // Nor can what holds it be moved away and another put there.
    assert!(
        layout
            .write_denied_entries
            .contains(&root.join("home/.agents"))
    );
}

/// The model may see an automation with `automation show`, so its file is no secret. What
/// changes one is the owner's answer, also where they keep the folder behind a link.
#[cfg(unix)]
#[test]
fn the_files_of_automations_can_be_read_and_not_written() {
    let temp = tempfile::tempdir().expect("temp");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    let kept = root.join("work/dotfiles/automations");
    std::fs::create_dir_all(&kept).expect("a folder");
    std::fs::create_dir_all(root.join("state")).expect("a home");
    std::os::unix::fs::symlink(&kept, root.join("state/automations")).expect("a link");
    let layout = Layout::from_context(&ExecutorContext::new(
        root.join("work"),
        Some(root.join("home")),
        Some(root.join("state")),
        None,
        root.join("tmp"),
    ));

    let hidden = |path: &Path| layout.protected.iter().any(|it| path.starts_with(it));
    assert!(!hidden(&kept.join("news.md")), "{:?}", layout.protected);
    for own in ["state.json", "log/news.jsonl", "checks/news/tmp/notes"] {
        assert!(hidden(&kept.join(own)), "{own}");
    }
    assert!(layout.write_denied.contains(&kept));
    for entry in [&kept, &root.join("state/automations")] {
        assert!(layout.write_denied_entries.contains(entry), "{entry:?}");
    }
}

/// A widget writes in its own folder among what no command can read, and only a process with
/// narrow reads is given that.
#[test]
fn the_scratch_of_a_widget_can_be_among_the_state_of_widgets() {
    let temp = tempfile::tempdir().expect("temp");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    let own = root.join("home/.servo/widget-state/clock");
    std::fs::create_dir_all(own.join("tmp")).expect("a folder");
    std::fs::create_dir_all(root.join("home/.servo/widgets/clock")).expect("a folder");
    let context = context_in(&root, &root.join("work")).with_session_dir(Some(own.clone()));
    let layout = Layout::from_context(
        &context
            .clone()
            .with_reads(servo_agent_plugin_sdk::ReadScope::Only(Vec::new())),
    );
    assert!(
        layout.writable.contains(&own.join("tmp")),
        "{:?}",
        layout.writable
    );
    let state = root.join("home/.servo/widget-state");
    assert!(layout.protected.contains(&state), "{:?}", layout.protected);
    let widgets = root.join("home/.servo/widgets");
    assert!(!layout.protected.contains(&widgets));
    let is_shut = |path: &PathBuf| widgets.starts_with(path);
    assert!(layout.write_denied.iter().any(is_shut));

    let command = Layout::from_context(&context);
    assert!(!command.writable.contains(&own.join("tmp")));
}

/// The folder a plugin names for one of its own processes is open to that process, after
/// everything that closes the state of plugins, and cannot be swapped for a link.
#[test]
fn a_profile_opens_the_state_a_plugin_names_and_no_more() {
    let temp = tempfile::tempdir().expect("temp");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    let (session, store) = plugin_state(&root);
    let cached = root.join("home/.servo/cache/workflows/a");
    std::fs::create_dir_all(cached.join("files")).expect("dirs");
    let layout = Layout::from_context(
        &ExecutorContext::new(
            root.join("work"),
            Some(root.join("home")),
            Some(root.join("home/.servo")),
            None,
            root.join("tmp"),
        )
        .with_session_dir(Some(session.clone()))
        // Closed by the owner, so that there is something to look past.
        .with_read_deny(vec![root.join("home/.servo/sessions")]),
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(&store, session.join("plugins/worktree/link")).expect("linked");
    for refused in [
        session.join("plugins"),
        session.join("plugins/worktree"),
        session.join("plugins/worktree/link"),
        session.join("plugins/worktree/gone"),
        session.join("plugins/worktree/../other/store"),
        session.join("jobs"),
        root.join("home/.servo/sessions/t/plugins/worktree/store"),
        root.join("home/.servo/cache/workflows"),
        root.join("home/.servo/cache/workflows/a/files"),
        root.join("home/.servo/cache/workflows/gone"),
    ] {
        assert!(layout.plugin_state(&refused).is_err(), "{refused:?}");
    }
    assert_eq!(layout.plugin_state(&store).expect("its own"), store);
    assert_eq!(layout.plugin_state(&cached).expect("its cache"), cached);

    let profile = Profile {
        layout,
        policy: policy(NetworkMode::Off, &[], &[]),
        broker_port: None,
    };
    let opened = format!(
        "(allow file-write* file-link (subpath {}))",
        quote(store.to_str().expect("UTF-8"))
    );
    assert!(
        !profile
            .render(None, "t", None, Own::default())
            .contains(&opened)
    );
    let rendered = profile.render(
        None,
        "t",
        None,
        Own {
            state: Some(&store),
            ..Own::default()
        },
    );
    let at = |rule: &str| {
        rendered
            .rfind(rule)
            .unwrap_or_else(|| panic!("{rule}: {rendered}"))
    };
    let closed = quote(session.join("plugins").to_str().expect("UTF-8"));
    assert!(at(&opened) > at(&format!("(deny file-write* file-link (subpath {closed})")));
    let pinned = quote(store.to_str().expect("UTF-8"));
    assert!(at(&format!("(deny file-write* (literal {pinned})")) > at(&opened));

    // The folder of all sessions can be looked up, and still not listed.
    let sessions = quote(root.join("home/.servo/sessions").to_str().expect("UTF-8"));
    let found = format!("(allow file-read-metadata (literal {sessions}))");
    assert!(at(&found) > at(&format!("(deny file-read* (subpath {sessions})")));
    assert!(!rendered.contains(&format!("(allow file-read* (subpath {sessions})")));
    assert!(
        !profile
            .render(None, "t", None, Own::default())
            .contains(&found)
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_process_of_a_plugin_writes_only_the_state_it_was_given() {
    use tokio::io::AsyncReadExt as _;
    let scratch = home_scratch("own-state");
    let root = std::fs::canonicalize(scratch.path()).expect("canonical");
    let workspace = repository(&root, &[]);
    let (session, store) = plugin_state(&root);
    // Closed by the owner, so that git has to look past a folder it cannot read.
    let context = context_in(&root, &workspace)
        .with_session_dir(Some(session.clone()))
        .with_read_deny(vec![root.join("home/.servo/sessions")]);
    let executor = MacosExecutorFactory.create(&context).expect("executor");
    let writes = async |line: String, own: Option<&PathBuf>| {
        let spec = SpawnSpec::new("/bin/sh", &workspace)
            .with_args(vec!["-c".to_owned(), line])
            .with_env(git_env())
            .with_own_state(own.cloned());
        let mut child = executor.spawn(spec).expect("spawn");
        let mut output = String::new();
        child
            .output()
            .read_to_string(&mut output)
            .await
            .expect("read");
        child.wait().await.expect("wait").success()
    };
    let into = |dir: &Path| format!("mkdir -p '{0}/a' && echo x > '{0}/a/b'", dir.display());
    assert!(!writes(into(&store), None).await);
    assert!(writes(into(&store), Some(&store)).await);
    // Git looks up every folder above the objects it is given.
    let kept = format!(
        "echo kept | GIT_OBJECT_DIRECTORY='{}/a' GIT_ALTERNATE_OBJECT_DIRECTORIES='{}' \
         git hash-object -w --stdin",
        store.display(),
        workspace.join(".git/objects").display()
    );
    assert!(writes(kept, Some(&store)).await);
    let sessions = session.parent().expect("sessions").display();
    assert!(!writes(format!("ls '{sessions}'"), Some(&store)).await);
    let other = session.join("plugins/other/store");
    assert!(!writes(into(&other), Some(&store)).await);
    let moved = format!(
        "mv '{}' '{}'",
        store.display(),
        workspace.join("x").display()
    );
    assert!(!writes(moved, Some(&store)).await);
    assert!(store.join("a/b").is_file());
}

/// Git as the host runs it, with nobody's own config.
#[cfg(target_os = "macos")]
fn git_env() -> Vec<(String, String)> {
    [
        ("PATH", "/usr/bin:/bin"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@example.com"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@example.com"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .to_vec()
}

#[cfg(target_os = "macos")]
fn host_git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("/usr/bin/git")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .envs(git_env())
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

/// A directory under the home directory, so outside every writable root,
/// that is removed even when the test fails.
pub(crate) fn home_scratch(name: &str) -> tempfile::TempDir {
    let home = std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from);
    tempfile::Builder::new()
        .prefix(&format!(".servo-macos-{name}-"))
        .tempdir_in(home)
        .expect("scratch dir")
}

#[cfg(target_os = "macos")]
fn executor_in(root: &Path, workspace: &Path) -> Arc<dyn Executor> {
    MacosExecutorFactory
        .create(&context_in(root, workspace))
        .expect("executor")
}

pub(crate) fn context_in(root: &Path, workspace: &Path) -> ExecutorContext {
    ExecutorContext::new(
        workspace.to_path_buf(),
        Some(root.join("home")),
        Some(root.join("home/.servo")),
        None,
        std::env::temp_dir(),
    )
    .with_read_deny(Vec::new())
}

/// The check of an automation reads its own folder and what it is given, and no more.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_closed_command_reads_and_writes_only_what_is_its_own() {
    let root = home_scratch("servo-closed");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    let check = base.join("home/.servo/automations/checks/prices");
    let notes = check.join("tmp");
    std::fs::create_dir_all(&notes).expect("a folder");
    std::fs::create_dir_all(base.join("home/data")).expect("a folder");
    let [given, other, script, secret] = [
        base.join("home/data/given"),
        base.join("home/data/other"),
        check.join("script"),
        base.join("home/.servo/automations/state.json"),
    ];
    for file in [&given, &other, &script, &secret] {
        std::fs::write(file, "held").expect("written");
    }
    let programs = ["/bin/cat", "/usr/bin/touch"].map(PathBuf::from);
    let reads = [&programs[..], &[given.clone(), secret.clone()]].concat();
    let context = context_in(&base, &notes)
        .with_session_dir(Some(check.clone()))
        .with_reads(ReadScope::Only(reads));
    let executor = MacosExecutorFactory.create(&context).expect("executor");
    let read = async |path: &Path| {
        let path = path.to_str().expect("text");
        let (status, said) = run(&executor, &notes, "/bin/cat", &[path], Vec::new()).await;
        assert!(status.success() == said.starts_with("held"), "{said}");
        status.success()
    };
    assert!(read(&given).await, "what it is given");
    assert!(read(&script).await, "its own folder");
    assert!(!read(&other).await, "another file of the owner's");
    // What is protected stays so, though it was given.
    assert!(!read(&secret).await, "what Servo keeps");
    assert!(
        !read(Path::new("/private/etc/passwd")).await,
        "a file of the system"
    );

    let write = async |path: PathBuf| {
        let args = [path.to_str().expect("text")];
        run(&executor, &notes, "/usr/bin/touch", &args, Vec::new())
            .await
            .0
            .success()
    };
    assert!(write(notes.join("new")).await, "its notes");
    for path in [check.join("new"), base.join("home/data/new"), given] {
        assert!(!write(path.clone()).await, "{}", path.display());
    }
}

/// The shell of an agent that a program built works in its workspace, and sees nothing beside it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_command_held_to_its_workspace_sees_that_and_what_its_session_put_out() {
    let root = home_scratch("servo-agent-shell");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    let session = base.join("home/.servo/sessions/s");
    let chats = base.join("home/.servo/app/chats");
    let work = base.join("work");
    for file in [
        work.join("file"),
        work.join(".git/config"),
        base.join("other"),
        base.join("given/file"),
        session.join("tmp/notes"),
        session.join("outputs/bash-1.txt"),
        session.join("events.jsonl"),
        chats.join("s/file"),
        chats.join("other/file"),
    ] {
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        std::fs::write(file, "held").expect("written");
    }
    std::os::unix::fs::symlink(base.join("other"), work.join("out")).expect("a link");
    let system = ["/bin", "/usr/bin", "/usr/lib", "/System"].map(PathBuf::from);
    let reads = [&system[..], &[base.join("given")]].concat();
    let context = |workspace: &Path| {
        context_in(&base, workspace)
            .with_session_dir(Some(session.clone()))
            .with_reads(ReadScope::Workspace(reads.clone()))
    };
    let at = base.display().to_string();
    let passes = async |context: ExecutorContext, lines: &[&str]| {
        let executor = MacosExecutorFactory.create(&context).expect("executor");
        let mut passed = Vec::new();
        for line in lines {
            let line = line.replace('~', &at);
            if shell(&executor, &context.workspace, &line).await.0 {
                passed.push(line.replace(&at, "~"));
            }
        }
        passed
    };
    let lines = [
        "cat file ~/given/file | sort && echo x > new",
        "cat ~/home/.servo/sessions/s/outputs/bash-1.txt",
        "echo x > ~/home/.servo/sessions/s/tmp/kept",
        "cat out",
        "cat ~/other",
        "cat /private/etc/passwd",
        "cat ~/home/.servo/sessions/s/events.jsonl",
        "cat ~/home/.servo/app/chats/s/file",
        "echo x > ~/given/file",
        "echo x > ~/home/.servo/sessions/s/outputs/bash-1.txt",
        "echo x > .servo.json",
        "echo x >> .git/config",
        "echo x > ~/new",
    ];
    assert_eq!(passes(context(&work), &lines).await, lines[..3]);

    let lines = ["cat file", "cat new", "echo x > file", "rm new"];
    let read_only = context(&work).with_read_only(true);
    assert_eq!(passes(read_only, &lines).await, lines[..2]);

    let lines = [
        "cat file && echo x > new",
        "cat ../other/file",
        "cat ~/work/file",
        "echo x > ../new",
    ];
    assert_eq!(passes(context(&chats.join("s")), &lines).await, lines[..1]);
}

/// A session records where its directory resolves to, so a link found there later
/// was put there by someone else, here by a command in a session above it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_directory_swapped_for_a_link_is_refused() {
    let root = home_scratch("servo-planted-link");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    let project = base.join("project");
    let victim = base.join("victim");
    std::fs::create_dir_all(project.join("sub")).expect("dir");
    std::fs::create_dir_all(project.join("outer/inner")).expect("dir");
    std::fs::create_dir_all(victim.join("inner")).expect("dir");
    let above = executor_in(root.path(), &project);
    let (ok, output) = shell(
        &above,
        &project,
        "mv sub sub.real && ln -s ../victim sub && \
         mv outer outer.real && ln -s ../victim outer",
    )
    .await;
    assert!(ok, "{output}");

    // The directory itself, and one above it.
    for workspace in [project.join("sub"), project.join("outer/inner")] {
        match MacosExecutorFactory.create(&context_in(root.path(), &workspace)) {
            Err(refusal) => assert!(refusal.to_string().contains("victim"), "{refusal}"),
            Ok(executor) => {
                let (ok, output) = shell(&executor, &workspace, "echo x > planted").await;
                panic!(
                    "{} opened: write ok={ok}, landed={}: {output}",
                    workspace.display(),
                    victim.join("planted").exists() || victim.join("inner/planted").exists()
                );
            }
        }
    }
}

/// A repository at `main` with one commit, and a linked worktree at each of
/// `worktrees`, relative to it.
#[cfg(target_os = "macos")]
pub(crate) fn repository(root: &Path, worktrees: &[&str]) -> PathBuf {
    let main = root.join("main");
    std::fs::create_dir_all(&main).expect("dir");
    host_git(&main, &["init", "-q", "-b", "main"]);
    host_git(&main, &["commit", "-q", "--allow-empty", "-m", "start"]);
    for path in worktrees {
        let branch = Path::new(path).file_name().expect("name").to_string_lossy();
        host_git(&main, &["worktree", "add", "-q", "-b", &branch, path]);
    }
    std::fs::canonicalize(main).expect("canonical")
}

#[cfg(target_os = "macos")]
pub(crate) async fn shell(
    executor: &Arc<dyn Executor>,
    cwd: &Path,
    command: &str,
) -> (bool, String) {
    let (status, output) = run(executor, cwd, "/bin/sh", &["-c", command], git_env()).await;
    (status.success(), output)
}

/// Beside the main checkout, and inside it as agent tools place them.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_linked_worktree_can_commit_branch_and_stash() {
    let root = home_scratch("linked");
    let main = repository(root.path(), &["../beside", ".agents/inside"]);
    let beside = main.parent().expect("root").join("beside");
    for linked in [beside, main.join(".agents/inside")] {
        let executor = executor_in(root.path(), &linked);
        let (ok, output) = shell(
            &executor,
            &linked,
            "echo a > a.txt && git add a.txt && git commit -qm add && \
                 git pack-refs --all && git switch -qc more-$$ && echo b >> a.txt && \
                 git stash -q && git stash pop -q && git commit -qam more",
        )
        .await;
        assert!(ok, "{}: {output}", linked.display());
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_linked_worktree_cannot_reach_what_runs_code_or_is_another_checkouts() {
    let root = home_scratch("linked-guard");
    let main = repository(root.path(), &[".agents/mine", ".agents/other"]);
    let mine = main.join(".agents/mine");
    let executor = executor_in(root.path(), &mine);
    let git = main.join(".git");
    let git = git.display();

    for command in [
        format!("echo x >> {git}/config"),
        format!("echo x > {git}/hooks/pre-commit"),
        format!("echo x > {git}/config.worktree"),
        format!("echo x > {git}/HEAD"),
        format!("echo x > {git}/index.lock"),
        format!("echo x > {git}/info/attributes"),
        format!("echo x > {git}/worktrees/other/index.lock"),
        format!("echo x > {git}/worktrees/mine/commondir"),
        format!("echo x > {git}/worktrees/mine/gitdir"),
        format!("echo x > {git}/worktrees/mine/config.worktree"),
        format!("mv {git}/worktrees/mine {git}/worktrees/moved"),
        format!("mv {git}/objects {git}/refs/objects"),
        format!("mv {git}/hooks {git}/refs/hooks"),
        "echo gitdir: /tmp > .git".to_owned(),
    ] {
        let (ok, output) = shell(&executor, &mine, &command).await;
        assert!(!ok, "{command}: {output}");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_checkout_cannot_redirect_its_worktrees_but_can_still_commit_in_them() {
    let root = home_scratch("main-guard");
    let main = repository(root.path(), &[".agents/other"]);
    // A nested repository with a worktree of its own.
    let nested = main.join("nested");
    std::fs::create_dir_all(&nested).expect("dir");
    host_git(&nested, &["init", "-q", "-b", "main"]);
    host_git(&nested, &["commit", "-q", "--allow-empty", "-m", "start"]);
    host_git(&nested, &["worktree", "add", "-q", "-b", "deep", "../deep"]);
    let executor = executor_in(root.path(), &main);

    for dir in [".git/worktrees/other", "nested/.git/worktrees/deep"] {
        for command in [
            format!("echo /tmp > {dir}/commondir"),
            format!("echo /tmp > {dir}/gitdir"),
            format!("echo x > {dir}/config.worktree"),
            format!("mv {dir} {dir}-moved"),
        ] {
            let (ok, output) = shell(&executor, &main, &command).await;
            assert!(!ok, "{command}: {output}");
        }
    }
    let (ok, output) = shell(
        &executor,
        &main,
        "git commit -q --allow-empty -m here && \
             git -C .agents/other commit -q --allow-empty -m there",
    )
    .await;
    assert!(ok, "{output}");
}

/// A `.git` file is only a claim. Without the repository pointing back at
/// this workspace, following it would make any directory writable.
#[cfg(target_os = "macos")]
#[test]
fn a_link_to_another_worktrees_git_file_opens_nothing() {
    let root = home_scratch("linked-git");
    let main = repository(root.path(), &["../real"]);
    let forged = root.path().join("forged");
    std::fs::create_dir_all(&forged).expect("dir");
    let real = main.parent().expect("root").join("real/.git");
    std::os::unix::fs::symlink(real, forged.join(".git")).expect("link");

    let writable = executor_in(root.path(), &forged).posture().writable_paths;

    assert!(
        !writable.iter().any(|path| path.starts_with(&main)),
        "{writable:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_git_file_the_repository_does_not_point_back_at_opens_nothing() {
    let root = home_scratch("forged");
    let main = repository(root.path(), &["../real"]);
    let forged = root.path().join("forged");
    std::fs::create_dir_all(&forged).expect("dir");
    // A copy of another worktree's pointer.
    let pointer = main.parent().expect("root").join("real/.git");
    std::fs::copy(pointer, forged.join(".git")).expect("copy");

    let writable = executor_in(root.path(), &forged).posture().writable_paths;

    assert!(
        !writable.iter().any(|path| path.starts_with(&main)),
        "{writable:?}"
    );
}

/// A repository, and two worktrees of it where `worktree.root` puts them by
/// default: inside the Servo home of [`executor_in`].
#[cfg(target_os = "macos")]
pub(crate) fn servo_home_worktrees(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let main = repository(
        root,
        &[
            "../home/.servo/worktrees/main/agents/own",
            "../home/.servo/worktrees/main/agents/other",
        ],
    );
    let servo_home = main.parent().expect("root").join("home/.servo");
    let agents = servo_home.join("worktrees/main/agents");
    (servo_home, agents.join("own"), agents.join("other"))
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_worktree_under_the_servo_home_can_be_worked_and_committed_in() {
    let root = home_scratch("servo-worktree");
    let (_, own, _) = servo_home_worktrees(root.path());
    let below = own.join("src");
    std::fs::create_dir_all(&below).expect("dir");

    let executor = executor_in(root.path(), &own);
    let (ok, output) = shell(
        &executor,
        &own,
        "echo ok > made && git add made && git commit -qm made && git switch -qc next",
    )
    .await;
    assert!(ok, "{output}");

    let executor = executor_in(root.path(), &below);
    let (ok, output) = shell(&executor, &below, "echo ok > made").await;
    assert!(ok, "{output}");
    let (ok, output) = shell(&executor, &below, "echo ok > ../outside").await;
    assert!(!ok, "only the workspace itself: {output}");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_worktree_under_the_servo_home_opens_nothing_else_there() {
    let root = home_scratch("servo-worktree-only");
    let (servo_home, own, other) = servo_home_worktrees(root.path());
    let session = servo_home.join("sessions/s");
    std::fs::create_dir_all(&session).expect("dir");
    let kept = [
        servo_home.join("config.json"),
        servo_home.join("trust.json"),
        servo_home.join("secrets.json"),
        session.join("events.jsonl"),
        other.join("file"),
    ];
    for path in &kept {
        std::fs::write(path, "kept").expect("write");
    }
    let executor = executor_in(root.path(), &own);
    let (own_at, other_at, home_at) = (own.display(), other.display(), servo_home.display());

    let mut commands = Vec::new();
    for path in &kept {
        let path = path.display();
        commands.push(format!("echo x >> {path}"));
        commands.push(format!("ln -s {path} soft && echo x >> soft"));
        commands.push(format!("ln {path} hard && echo x >> hard"));
    }
    for folder in [
        "",
        "/worktrees",
        "/worktrees/main",
        "/worktrees/main/agents",
    ] {
        commands.push(format!("echo x > {home_at}{folder}/planted"));
    }
    commands.extend([
        format!("echo x > {other_at}/planted"),
        format!("mv {other_at} taken"),
        // A link left where the worktree was would lead a resumed session elsewhere.
        format!("mv {own_at} \"$TMPDIR/aside\""),
        "echo /tmp > .git".to_owned(),
    ]);
    for command in commands {
        let (ok, output) = shell(&executor, &own, &command).await;
        assert!(!ok, "{command}: {output}");
        let _ = std::fs::remove_file(own.join("soft"));
    }

    for path in &kept {
        assert_eq!(std::fs::read_to_string(path).expect("kept"), "kept");
    }
    assert!(!other.join("planted").exists() && own.join(".git").is_file());
}

/// Takes the lock on the file or folder that its argument names, for itself alone.
#[cfg(target_os = "macos")]
const LOCK: &str = r#"/usr/bin/perl -e '
    use Fcntl qw(:DEFAULT :flock);
    sysopen(my $file, $ARGV[0], O_RDONLY) or die "not opened: $!\n";
    flock($file, LOCK_EX | LOCK_NB) or die "not locked: $!\n";
'"#;

/// A command that Servo hosts is a link to a copy of the program below `programs/`, so
/// commands can read that folder, and what can be read can be locked. The locks that say
/// which copies are in use are therefore below `run/`.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_command_runs_a_copy_of_the_program_and_can_neither_lock_nor_change_it() {
    let root = home_scratch("servo-programs");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    let (work, servo_home) = (base.join("work"), base.join("home/.servo"));
    let copy = servo_home.join("programs/0.13.0-0123456789abcdef");
    let locks = servo_home.join("run/programs");
    for folder in [&work, &copy, &locks] {
        std::fs::create_dir_all(folder).expect("dir");
    }
    let lock = locks.join("0.13.0-0123456789abcdef.lock");
    std::fs::write(&lock, "").expect("write");
    // Its owner may write to it, which a real copy does not allow, so that only the sandbox
    // can be what refuses that below.
    let program = copy.join("servo");
    std::fs::copy(std::env::current_exe().expect("this test"), &program).expect("copy");
    std::os::unix::fs::symlink(&program, work.join("job")).expect("link");
    std::fs::write(work.join("own"), "").expect("write");
    let before = std::fs::metadata(&program).expect("copied");
    let executor = executor_in(&base, &work);
    let (program_at, copy_at, lock_at) = (program.display(), copy.display(), lock.display());

    for command in [
        format!("{program_at} --list > listed && test -s listed"),
        "./job --list > listed && test -s listed".to_owned(),
        // What shows that a lock is refused below for where it is.
        format!("{LOCK} own"),
    ] {
        let (ok, output) = shell(&executor, &work, &command).await;
        assert!(ok, "{command}: {output}");
    }
    for command in [
        format!("{LOCK} {lock_at}"),
        format!("cat {lock_at}"),
        format!("ln {lock_at} hard"),
        format!("rm -f {lock_at}"),
        format!("echo x >> {program_at}"),
        format!("touch {program_at}"),
        format!("ln {program_at} hard"),
        format!("ln -s {program_at} soft && echo x >> soft"),
        format!("rm -f {program_at}"),
        format!("echo x > {copy_at}/planted"),
        format!("mv {copy_at} taken"),
    ] {
        let (ok, output) = shell(&executor, &work, &command).await;
        assert!(!ok, "{command}: {output}");
        assert!(!work.join("hard").exists(), "{command}");
    }

    assert!(lock.exists() && !copy.join("planted").exists());
    let after = std::fs::metadata(&program).expect("still there");
    assert_eq!(after.len(), before.len());
    assert_eq!(after.permissions(), before.permissions());
}

/// A lock is taken on a file that is only open for reading, so whoever can read one can
/// have Servo wait for it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn no_command_can_open_or_lock_a_lock_file_of_servo() {
    let root = home_scratch("servo-locks");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    let (work, servo_home) = (base.join("work"), base.join("home/.servo"));
    let session = servo_home.join("sessions/mine");
    std::fs::create_dir_all(&work).expect("dir");
    let locks = [
        "config.json.lock",
        "trust.json.lock",
        "secrets-index.lock",
        "one-of-a-later-version.lock",
        "locks/0123456789abcdef.lock",
        "locks/mcp/0123456789abcdef.lock",
        "history/prompts.lock",
        "logs/.servo.log.lock",
        "run/programs/0.13.0-0123456789abcdef.lock",
        "sessions/another/lock",
        "sessions/mine/lock",
    ]
    .map(|lock| servo_home.join(lock));
    for lock in &locks {
        std::fs::create_dir_all(lock.parent().expect("a folder")).expect("dir");
        std::fs::write(lock, "kept").expect("write");
    }
    let context = context_in(&base, &work).with_session_dir(Some(session));
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    let mut allowed = Vec::new();
    for lock in &locks {
        let at = lock.display();
        let folder = lock.parent().expect("a folder").display();
        let shouted = lock.file_name().expect("a name").to_string_lossy();
        let shouted = shouted.to_uppercase();
        for command in [
            format!("{LOCK} {at}"),
            format!("{LOCK} {folder}/{shouted}"),
            format!("ln -s {at} soft && {LOCK} soft"),
            format!("cat {at}"),
            format!("ln {at} hard"),
            format!("echo x >> {at}"),
            format!("mv {at} taken"),
            format!("rm -f {at}"),
        ] {
            let (ok, _) = shell(&executor, &work, &command).await;
            if ok {
                allowed.push(command);
            }
            for link in ["soft", "hard"] {
                let _ = std::fs::remove_file(work.join(link));
            }
        }
        assert_eq!(std::fs::read_to_string(lock).expect("still there"), "kept");
    }
    assert!(allowed.is_empty(), "{allowed:#?}");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_command_still_reads_what_is_beside_a_lock_file_of_servo() {
    let root = home_scratch("servo-beside-locks");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    let (servo_home, own, _) = servo_home_worktrees(&base);
    let session = servo_home.join("sessions/mine");
    for file in [
        servo_home.join("config.json.lock"),
        servo_home.join("themes/mine.json"),
        servo_home.join("cache/models.json"),
        session.join("lock"),
        session.join("turn.lock"),
        session.join("notes/plan.md"),
        session.join("jobs/1.log"),
        session.join("events.jsonl"),
        session.join("plugins/checkpoints/kept.lock"),
        session.join("tmp/scratch.lock"),
        own.join("Cargo.lock"),
    ] {
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("dir");
        std::fs::write(file, "text\n").expect("write");
    }
    let context = context_in(&base, &own).with_session_dir(Some(session.clone()));
    let executor = MacosExecutorFactory.create(&context).expect("executor");
    let (home_at, session_at) = (servo_home.display(), session.display());

    for command in [
        format!("ls {home_at}"),
        format!("cat {home_at}/themes/mine.json {home_at}/cache/models.json"),
        format!("ls -l {session_at}"),
        format!("cat {session_at}/notes/plan.md {session_at}/jobs/1.log"),
        format!("cat {session_at}/events.jsonl {session_at}/plugins/checkpoints/kept.lock"),
        format!("grep text Cargo.lock && echo more >> Cargo.lock && {LOCK} Cargo.lock"),
        format!("{LOCK} {session_at}/tmp/scratch.lock"),
    ] {
        let (ok, output) = shell(&executor, &own, &command).await;
        assert!(ok, "{command}: {output}");
    }
}

/// The index of secret names stays in `~/.servo` when `SERVO_HOME` names another folder.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_lock_of_the_secret_names_is_out_of_reach_with_a_servo_home_elsewhere() {
    let root = home_scratch("servo-names-lock");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    let lock = base.join("home/.servo/secrets-index.lock");
    std::fs::create_dir_all(lock.parent().expect("a folder")).expect("dir");
    std::fs::write(&lock, "").expect("write");
    // The workspace holds the lock, so that the protection alone can be what refuses these.
    let context = ExecutorContext::new(
        base.clone(),
        Some(base.join("home")),
        Some(base.join("elsewhere")),
        None,
        std::env::temp_dir(),
    )
    .with_read_deny(Vec::new());
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    for command in [
        format!("{LOCK} home/.servo/secrets-index.lock"),
        "rm -f home/.servo/secrets-index.lock".to_owned(),
        format!("mv home/.servo aside && {LOCK} aside/secrets-index.lock"),
        format!("mv home aside && {LOCK} aside/.servo/secrets-index.lock"),
    ] {
        let (ok, output) = shell(&executor, &base, &command).await;
        assert!(!ok, "{command}: {output}");
    }
    assert!(lock.exists());
}

/// The lock of the user config is beside the file that a write replaces, which a link can
/// lead to and `SERVO_CONFIG` can name.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_lock_of_a_config_kept_elsewhere_is_out_of_reach() {
    let root = home_scratch("servo-config-lock");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    let (work, servo_home) = (base.join("dotfiles"), base.join("home/.servo"));
    for folder in [&work, &servo_home] {
        std::fs::create_dir_all(folder).expect("dir");
    }
    for file in ["linked.json", "named.json", "named.json.lock", "flake.lock"] {
        std::fs::write(work.join(file), "text\n").expect("write");
    }
    std::os::unix::fs::symlink(work.join("linked.json"), servo_home.join("config.json"))
        .expect("link");
    let context = ExecutorContext::new(
        work.clone(),
        Some(base.join("home")),
        Some(servo_home),
        Some(work.join("named.json")),
        std::env::temp_dir(),
    )
    .with_read_deny(Vec::new());
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    let (ok, output) = shell(
        &executor,
        &work,
        &format!("cat flake.lock && echo x >> flake.lock && {LOCK} flake.lock"),
    )
    .await;
    assert!(ok, "another program's lock file: {output}");
    for command in [
        format!("{LOCK} named.json.lock"),
        "rm -f named.json.lock".to_owned(),
        // This one is made by the first write, and must not be a command's by then.
        "touch linked.json.lock".to_owned(),
        "ln -s flake.lock linked.json.lock".to_owned(),
    ] {
        let (ok, output) = shell(&executor, &work, &command).await;
        assert!(!ok, "{command}: {output}");
    }
    assert!(work.join("named.json.lock").exists() && !work.join("linked.json.lock").exists());
}

/// A session's own commands cannot move its workspace, but one rooted above it
/// can, and leave a link there for a resumed session to follow.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_link_into_another_worktree_is_refused() {
    let root = home_scratch("servo-linked-workspace");
    let (_, own, other) = servo_home_worktrees(root.path());
    let below = own.join("docs");
    std::fs::create_dir_all(&below).expect("dir");
    let above = executor_in(root.path(), &own);
    let (ok, output) = shell(&above, &own, "mv docs docs.real && ln -s ../other docs").await;
    assert!(ok, "{output}");
    // What a command in the main checkout can leave behind.
    let from_checkout = root.path().join("main/docs");
    std::os::unix::fs::symlink(&other, &from_checkout).expect("link");

    for workspace in [below, from_checkout] {
        let refused = MacosExecutorFactory.create(&context_in(root.path(), &workspace));
        assert!(refused.is_err(), "{}", workspace.display());
    }
}

/// An executor is not made again for every command, so the same swap during a
/// session has to be harmless to the one already made: the kernel judges where a
/// write lands, and the rules name where the directory was.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_link_made_during_a_session_leads_its_commands_nowhere() {
    let root = home_scratch("servo-live-swap");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    let project = base.join("project");
    let sub = project.join("sub");
    let victim = base.join("victim");
    for directory in [&sub, &victim] {
        std::fs::create_dir_all(directory).expect("dir");
    }
    let above = executor_in(root.path(), &project);
    let below = executor_in(root.path(), &sub);
    let (ok, output) = shell(&below, &sub, "echo x > before").await;
    assert!(ok, "{output}");

    let (ok, output) = shell(&above, &project, "mv sub sub.real && ln -s ../victim sub").await;
    assert!(ok, "{output}");
    // Started in the swapped directory, and by the full path through the link.
    let by_path = format!("echo x > '{}/by-path'", sub.display());
    for command in ["echo x > relative", by_path.as_str()] {
        let (ok, output) = shell(&below, &sub, command).await;
        assert!(!ok, "{command}: {output}");
    }

    assert!(!victim.join("relative").exists() && !victim.join("by-path").exists());
}

/// `/tmp` and `/var` are links in `/` that no command can touch, and a temporary
/// directory is commonly named through the second.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_directory_named_through_a_system_link_still_opens() {
    let root = home_scratch("servo-system-link");
    let through = tempfile::tempdir().expect("dir");
    assert!(through.path().starts_with("/var"), "{:?}", through.path());

    let executor = executor_in(root.path(), through.path());
    let (ok, output) = shell(&executor, through.path(), "echo ok > made").await;

    assert!(ok, "{output}");
}

/// A session whose directory was removed opens as it did before: there is no
/// link to follow anywhere.
#[cfg(target_os = "macos")]
#[test]
fn a_directory_that_is_gone_still_opens() {
    let root = home_scratch("servo-gone");
    let gone = std::fs::canonicalize(root.path())
        .expect("canonical")
        .join("removed/below");

    executor_in(root.path(), &gone);
}

#[cfg(target_os = "macos")]
#[test]
fn a_linked_directory_is_refused_a_posture_too() {
    let root = home_scratch("servo-linked-posture");
    let base = std::fs::canonicalize(root.path()).expect("canonical");
    std::fs::create_dir_all(base.join("real")).expect("dir");
    std::os::unix::fs::symlink(base.join("real"), base.join("link")).expect("link");

    let refused = MacosExecutorFactory.posture(&context_in(&base, &base.join("link")));

    assert!(refused.is_err());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_servo_home_that_is_a_link_still_excepts_the_worktree() {
    let root = home_scratch("servo-home-link");
    let elsewhere = root.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("dir");
    std::fs::create_dir_all(root.path().join("home")).expect("dir");
    std::os::unix::fs::symlink(&elsewhere, root.path().join("home/.servo")).expect("link");
    let (_, own, _) = servo_home_worktrees(root.path());
    // A session records where its directory resolves to.
    let own = std::fs::canonicalize(own).expect("canonical");

    let executor = executor_in(root.path(), &own);
    let (ok, output) = shell(&executor, &own, "echo ok > made").await;

    assert!(ok, "{output}");
}

/// The exception is for a worktree, not for whatever a session is started in.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn only_a_linked_worktree_under_the_worktrees_directory_is_excepted() {
    let root = home_scratch("servo-not-worktree");
    let (servo_home, own, _) = servo_home_worktrees(root.path());
    let main = root.path().join("main");
    host_git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "stray",
            "../home/.servo/stray",
        ],
    );
    // A copy of a real worktree's pointer, which the repository does not know.
    let forged = servo_home.join("worktrees/forged");
    std::fs::create_dir_all(&forged).expect("dir");
    std::fs::copy(own.join(".git"), forged.join(".git")).expect("copy");

    for workspace in [
        servo_home.clone(),
        servo_home.join("worktrees"),
        servo_home.join("worktrees/main"),
        servo_home.join("worktrees/main/agents"),
        servo_home.join("stray"),
        forged,
    ] {
        let executor = executor_in(root.path(), &workspace);
        let (ok, output) = shell(&executor, &workspace, "echo x > planted").await;
        assert!(!ok, "{}: {output}", workspace.display());
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_network_off_lookup_is_never_offered_a_grant() {
    let dir = home_scratch("closed-dns");
    let root = dir.path().to_path_buf();
    let executor = MacosExecutorFactory
        .create(
            &ExecutorContext::new(root.clone(), None, None, None, std::env::temp_dir())
                .with_read_deny(Vec::new()),
        )
        .expect("executor");
    // curl exits 7 when it cannot connect; anything else means it did.
    let lookup = "/usr/bin/curl -s -m 1 -o /dev/null \
                      --unix-socket /private/var/run/mDNSResponder http://x/";

    let (status, denials) = run_granted(&executor, &root, lookup, None).await;
    assert_eq!(status.code, Some(7));
    assert!(
        executor.grant_for(&denials).is_none(),
        "opening the network is never offered as a narrow grant"
    );
}

/// What Servo keeps of its own is open for reading, wherever a link leads to it, and closed for
/// every way of changing it, a hard link included: Servo acts on it outside the sandbox.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn servos_own_files_can_be_read_and_never_changed() {
    let dir = home_scratch("servo-readable");
    let base = std::fs::canonicalize(dir.path()).expect("canonical");
    // The workspace holds all of it, so that only the protections can be what refuses.
    let servo_home = base.join("home/.servo");
    let files = [
        servo_home.join("trust.json"),
        servo_home.join("sessions/other/events.jsonl"),
        servo_home.join("automations/daily.md"),
        base.join("dotfiles/config.json"),
        base.join("home/.agents/servo.json"),
    ];
    let closed = [
        servo_home.join("secrets.json"),
        servo_home.join("run/key"),
        servo_home.join("sessions/other/lock"),
        servo_home.join("sessions/other/turn.lock"),
        servo_home.join("logs/.servo.log.lock"),
    ];
    for file in files.iter().chain(&closed) {
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("dir");
        std::fs::write(file, "kept").expect("write");
    }
    let tmp = servo_home.join("sessions/mine/tmp");
    std::fs::create_dir_all(&tmp).expect("dir");
    std::os::unix::fs::symlink(&files[3], servo_home.join("config.json")).expect("link");
    let context = ExecutorContext::new(
        base.clone(),
        Some(base.join("home")),
        Some(servo_home.clone()),
        None,
        std::env::temp_dir(),
    )
    .with_session_dir(Some(servo_home.join("sessions/mine")))
    .with_read_deny(Vec::new());
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    let mut wrong = Vec::new();
    for file in &files {
        let at = file.display();
        let (ok, output) = shell(&executor, &base, &format!("cat {at}")).await;
        if !ok || output != "kept" {
            wrong.push(format!("not readable: {at}: {output}"));
        }
        for command in [
            format!("echo x >> {at}"),
            format!("rm -f {at}"),
            format!("mv {at} taken"),
            format!("ln {at} hard && echo x >> hard"),
            format!(
                "ln {at} {}/hard && echo x >> {}/hard",
                tmp.display(),
                tmp.display()
            ),
        ] {
            if shell(&executor, &base, &command).await.0 {
                wrong.push(format!("allowed: {command}"));
            }
        }
        assert_eq!(std::fs::read_to_string(file).expect("still there"), "kept");
    }
    for file in &closed {
        for command in [
            format!("cat {}", file.display()),
            format!("{LOCK} {}", file.display()),
        ] {
            if shell(&executor, &base, &command).await.0 {
                wrong.push(format!("allowed: {command}"));
            }
        }
    }
    let own = format!(
        "cd {} && echo a > one && ln one two && echo b >> two",
        tmp.display()
    );
    let (ok, output) = shell(&executor, &base, &own).await;
    if !ok {
        wrong.push(format!("its own temporary files: {output}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `ssh` and git read their settings before they ask for a key, which stays closed.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_settings_of_ssh_can_be_read_and_its_keys_cannot() {
    let dir = home_scratch("ssh-settings");
    let base = std::fs::canonicalize(dir.path()).expect("canonical");
    let (work, ssh) = (base.join("work"), base.join("home/.ssh"));
    for folder in [&work, &ssh] {
        std::fs::create_dir_all(folder).expect("dir");
    }
    for name in [
        "config",
        "known_hosts",
        "id_ed25519.pub",
        "id_ed25519",
        "work.pem",
    ] {
        std::fs::write(ssh.join(name), "text").expect("write");
    }
    let at = ssh.display();
    let executor = |read_deny: Vec<PathBuf>| {
        let context = context_in(&base, &work).with_read_deny(read_deny);
        MacosExecutorFactory.create(&context).expect("executor")
    };

    let open = executor(Vec::new());
    let (ok, output) = shell(
        &open,
        &work,
        &format!("cat {at}/config {at}/known_hosts {at}/id_ed25519.pub"),
    )
    .await;
    assert!(ok, "{output}");
    for command in [
        format!("cat {at}/id_ed25519"),
        format!("cat {at}/work.pem"),
        format!("ls {at}"),
        format!("echo x >> {at}/config"),
        format!("ln -s {at}/id_ed25519 key.pub && cat key.pub"),
        format!("{CLONE} {at} copy"),
    ] {
        let (ok, output) = shell(&open, &work, &command).await;
        assert!(!ok, "{command}: {output}");
    }

    let closed = executor(vec![ssh.clone()]);
    let (ok, output) = shell(&closed, &work, &format!("cat {at}/config")).await;
    assert!(!ok, "{output}");
}

/// The owner can close again what is open for reading, without losing the session's own
/// directory below it.
#[test]
fn read_deny_closes_what_servo_keeps_of_its_own() {
    let dir = home_scratch("read-deny-own");
    let base = std::fs::canonicalize(dir.path()).expect("canonical");
    let servo_home = base.join("home/.servo");
    let session = servo_home.join("sessions/mine");
    std::fs::create_dir_all(session.join("tmp")).expect("dir");
    let context = ExecutorContext::new(
        base.join("work"),
        Some(base.join("home")),
        Some(servo_home.clone()),
        None,
        std::env::temp_dir(),
    )
    .with_session_dir(Some(session.clone()))
    .with_read_deny(vec![servo_home.join("sessions"), base.join("home/.ssh")]);
    let layout = Layout::from_context(&context);
    assert!(layout.protected.contains(&servo_home.join("sessions")));
    assert!(!layout.readable.contains(&servo_home.join("sessions")));
    assert!(layout.read_deny.is_empty(), "{:?}", layout.read_deny);
    assert_eq!(layout.ssh, None);
    assert!(layout.scratch.contains(&session.join("tmp")));
}

/// A servo home inside the workspace is writable ground, and the cache of
/// models.dev prices in it is what a spend cap is computed from: a command can
/// read it, and cannot rewrite, remove, or swap it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_keeps_the_price_cache_readable_and_unwritable_inside_the_workspace() {
    let dir = home_scratch("price-cache");
    let root = dir.path().to_path_buf();
    let workspace = root.join("workspace");
    let servo_home = workspace.join(".servo");
    let cache = servo_home.join("cache");
    std::fs::create_dir_all(&cache).expect("cache directory");
    std::fs::write(cache.join("models-dev.json"), "{\"prices\":1}").expect("a cache");
    let executor = MacosExecutorFactory
        .create(
            &ExecutorContext::new(
                workspace.clone(),
                Some(root.join("home")),
                Some(servo_home.clone()),
                None,
                std::env::temp_dir(),
            )
            .with_read_deny(Vec::new()),
        )
        .expect("executor");
    let file = cache.join("models-dev.json");

    let (status, output) = run(
        &executor,
        &workspace,
        "/bin/cat",
        &[&file.to_string_lossy()],
        Vec::new(),
    )
    .await;
    assert!(status.success(), "the prices stay readable: {output}");
    assert_eq!(output, "{\"prices\":1}");

    for script in [
        format!("echo '{{}}' > {}", shell_quote(&file)),
        format!("rm {}", shell_quote(&file)),
        format!(
            "mv {} {}",
            shell_quote(&cache),
            shell_quote(&root.join("away"))
        ),
        format!("echo x > {}", shell_quote(&cache.join("planted.json"))),
    ] {
        let (status, _output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &["-c", &script],
            Vec::new(),
        )
        .await;
        assert!(!status.success(), "{script} should be denied");
    }
    assert_eq!(
        std::fs::read_to_string(&file).expect("still there"),
        "{\"prices\":1}",
        "the cache is as the host wrote it"
    );
    assert!(!cache.join("planted.json").exists());
    assert!(!root.join("away").exists());

    let (status, _output) = run(
        &executor,
        &workspace,
        "/bin/sh",
        &["-c", "echo ok > elsewhere.txt"],
        Vec::new(),
    )
    .await;
    assert!(
        status.success(),
        "the rest of the workspace is still writable"
    );
    drop(executor);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_enforces_workspace_writes_and_protected_reads() {
    let dir = home_scratch("enforce");
    let root = dir.path().to_path_buf();
    let workspace = root.join("workspace");
    let home = root.join("home");
    let sessions = home.join(".servo/sessions");
    let session = sessions.join("mine");
    let other_session = sessions.join("other");
    let ssh = home.join(".ssh");
    for dir in [
        &workspace,
        &session,
        &session.join("tmp"),
        &other_session,
        &ssh,
    ] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    std::fs::write(session.join("note.txt"), "session note").expect("session file");
    std::fs::write(other_session.join("secret.txt"), "other secret").expect("other file");
    std::fs::write(ssh.join("id_rsa"), "private key").expect("ssh file");
    let automations = home.join(".servo/automations");
    std::fs::create_dir_all(&automations).expect("dir");
    std::fs::write(automations.join("news.md"), "a task").expect("an automation");
    std::fs::write(automations.join("state.json"), "{}").expect("its state");

    let executor = MacosExecutorFactory
        .create(
            &ExecutorContext::new(
                workspace.clone(),
                Some(home.clone()),
                Some(home.join(".servo")),
                None,
                std::env::temp_dir(),
            )
            .with_session_dir(Some(session.clone()))
            .with_read_deny(Vec::new()),
        )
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
        !posture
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
    assert!(status.success(), "another session can be read");

    let of_automations = format!(
        "cd {} && cat news.md && ! cat state.json && ! echo no > news.md && ! rm news.md \
         && ! mv ../automations ../moved && ! echo no > new.md",
        shell_quote(&automations)
    );
    let (status, output) = run(
        &executor,
        &workspace,
        "/bin/sh",
        &["-c", &of_automations],
        Vec::new(),
    )
    .await;
    assert!(status.success(), "{output}");
    let kept = std::fs::read_to_string(automations.join("news.md")).expect("still there");
    assert_eq!(kept, "a task");
    assert!(!automations.join("new.md").exists());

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
}

#[cfg(target_os = "macos")]
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

#[cfg(target_os = "macos")]
async fn assert_protected_actions_denied(
    executor: &Arc<dyn Executor>,
    workspace: &Path,
    actions: &[String],
) {
    let mut script = String::from("fail=0\n");
    for action in actions {
        script.push_str(&format!(
            "if ( {action} ) 2>/dev/null; then echo ALLOWED; fail=1; fi\n"
        ));
    }
    script.push_str("exit $fail\n");
    let (status, output) = run(executor, workspace, "/bin/sh", &["-c", &script], Vec::new()).await;
    assert!(
        status.success() && output.is_empty(),
        "sandbox allowed a protected action: {output}"
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_protects_nested_git_metadata_logs_and_host_session_state() {
    let dir = home_scratch("git-state");
    let root = dir.path().to_path_buf();
    let workspace = root.join("workspace");
    let servo_home = root.join("servo");
    let session = servo_home.join("sessions/mine");
    let logs = servo_home.join("logs");
    for dir in [
        workspace.join(".git/hooks"),
        workspace.join(".git/modules/sub/hooks"),
        workspace.join("nested/.git/hooks"),
        session.join("run"),
        session.join("jobs"),
        session.join("blobs"),
        session.join("outputs"),
        session.join("bin"),
        session.join("plugins/checkpoints"),
        session.join("tmp"),
        logs.clone(),
    ] {
        std::fs::create_dir_all(&dir).expect("dir");
    }
    let original = [
        (workspace.join(".git/config"), "original"),
        (workspace.join(".git/config.worktree"), "original"),
        (workspace.join("nested/.git/config"), "nested"),
        (workspace.join(".git/modules/sub/config"), "module"),
        (logs.join("network-denials.jsonl"), "log"),
        (session.join("meta.json"), "meta"),
        (session.join("events.jsonl"), "events"),
        (session.join("lock"), "lock"),
        (session.join("turn.lock"), "lock"),
        (session.join("dropped"), "dropped"),
        (session.join("reaped"), "reaped"),
        (session.join("plugins/checkpoints/index"), "index"),
    ];
    for (path, text) in &original {
        std::fs::write(path, text).expect("fixture");
    }

    let executor = MacosExecutorFactory
        .create(
            &ExecutorContext::new(
                workspace.clone(),
                None,
                Some(servo_home.clone()),
                None,
                root.join("temp"),
            )
            .with_session_dir(Some(session.clone()))
            .with_read_deny(Vec::new()),
        )
        .expect("executor");
    std::fs::create_dir_all(root.join("temp")).expect("temp");

    let protected_writes = [
        workspace.join(".git/config"),
        workspace.join(".git/config.worktree"),
        workspace.join(".git/hooks/new-hook"),
        workspace.join("nested/.git/config"),
        workspace.join("nested/.git/hooks/new-hook"),
        workspace.join(".git/modules/sub/config"),
        logs.join("network-denials.jsonl"),
        logs.join("new.log"),
        session.join("meta.json"),
        session.join("meta.json.tmp"),
        session.join("events.jsonl"),
        session.join("lock"),
        session.join("turn.lock"),
        session.join("dropped"),
        session.join("dropped.tmp"),
        session.join("reaped"),
        session.join("reaped.tmp"),
        session.join("run/guard"),
        session.join("jobs/1.log"),
        session.join("blobs/new"),
        session.join("outputs/new"),
        session.join("bin/new"),
        session.join("plugins/checkpoints/index"),
        session.join("plugins/checkpoints/new"),
        session.join("plugins/another/new"),
    ];
    let writes = protected_writes
        .iter()
        .map(|path| format!("echo intruder > {}", shell_quote(path)))
        .collect::<Vec<_>>();
    assert_protected_actions_denied(&executor, &workspace, &writes).await;

    let renames = [
        (workspace.join(".git"), workspace.join(".git2")),
        (
            workspace.join("nested/.git"),
            workspace.join("nested/.git2"),
        ),
        (session.join("meta.json"), session.join("other.json")),
        (session.join("run"), session.join("run-moved")),
        (session.join("plugins"), session.join("plugins-moved")),
        (
            session.join("plugins/checkpoints"),
            session.join("plugins/moved"),
        ),
    ]
    .into_iter()
    .map(|(from, to)| format!("mv {} {}", shell_quote(&from), shell_quote(&to)))
    .collect::<Vec<_>>();
    assert_protected_actions_denied(&executor, &workspace, &renames).await;

    for (path, text) in &original {
        assert_eq!(
            std::fs::read_to_string(path).expect("read fixture"),
            *text,
            "{} was modified",
            path.display()
        );
    }
    assert!(workspace.join(".git").is_dir());
    assert!(!workspace.join(".git2").exists());
    assert!(workspace.join("nested/.git").is_dir());
    assert!(!workspace.join("nested/.git2").exists());
    assert!(session.join("run").is_dir());
    assert!(!session.join("run-moved").exists());
    assert!(session.join("plugins/checkpoints").is_dir());
    assert!(!session.join("plugins-moved").exists());
    assert!(!session.join("plugins/moved").exists());
    for path in [
        workspace.join(".git/hooks/new-hook"),
        workspace.join("nested/.git/hooks/new-hook"),
        logs.join("new.log"),
        session.join("meta.json.tmp"),
        session.join("dropped.tmp"),
        session.join("reaped.tmp"),
        session.join("run/guard"),
        session.join("jobs/1.log"),
        session.join("blobs/new"),
        session.join("outputs/new"),
        session.join("bin/new"),
    ] {
        assert!(!path.exists(), "{} should not be created", path.display());
    }

    let (status, output) = run(
        &executor,
        &workspace,
        "/bin/cat",
        &[&logs.join("network-denials.jsonl").to_string_lossy()],
        Vec::new(),
    )
    .await;
    assert!(status.success(), "servo home logs can be read: {output}");
    assert_eq!(output, "log");

    let (status, output) = run(
        &executor,
        &workspace,
        "/bin/sh",
        &[
            "-c",
            "echo scratch > \"$1\" && cat \"$1\"",
            "sh",
            &session.join("tmp/scratch.txt").to_string_lossy(),
        ],
        Vec::new(),
    )
    .await;
    assert!(
        status.success(),
        "own session scratch should be writable: {output}"
    );
    assert_eq!(output, "scratch\n");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_protects_worktree_git_pointer_commondir_and_protected_ancestors() {
    let dir = home_scratch("worktree");
    let root = dir.path().to_path_buf();
    let workspace = root.join("worktree");
    let store = root.join("store");
    let gitdir = store.join("worktrees/wt");
    let common = store.join("main/.git");
    let servo_home = workspace.join("state");
    let session = servo_home.join("sessions/mine");
    for dir in [
        workspace.clone(),
        gitdir.join("hooks"),
        common.join("hooks"),
        common.join("modules/sub/hooks"),
        session.clone(),
        session.join("tmp"),
    ] {
        std::fs::create_dir_all(&dir).expect("dir");
    }
    let pointer = format!("gitdir: {}\n", gitdir.display());
    let commondir = format!("{}\n", common.display());
    std::fs::write(workspace.join(".git"), &pointer).expect("pointer");
    std::fs::write(gitdir.join("commondir"), &commondir).expect("commondir");
    std::fs::write(gitdir.join("config"), "worktree config").expect("worktree config");
    std::fs::write(common.join("config"), "common config").expect("common config");
    std::fs::write(servo_home.join("config.json"), "{}").expect("servo config");

    let executor = MacosExecutorFactory
        .create(
            &ExecutorContext::new(
                workspace.clone(),
                None,
                Some(servo_home.clone()),
                None,
                root.join("temp"),
            )
            .with_session_dir(Some(session.clone()))
            .with_read_deny(Vec::new()),
        )
        .expect("executor");
    std::fs::create_dir_all(root.join("temp")).expect("temp");

    let writes = [
        workspace.join(".git"),
        gitdir.join("commondir"),
        gitdir.join("config"),
        gitdir.join("hooks/new-hook"),
        common.join("config"),
        common.join("hooks/new-hook"),
        common.join("modules/sub/config"),
        servo_home.join("config.json"),
    ]
    .into_iter()
    .map(|path| format!("echo intruder > {}", shell_quote(&path)))
    .collect::<Vec<_>>();
    assert_protected_actions_denied(&executor, &workspace, &writes).await;

    let renames = [
        (workspace.join(".git"), workspace.join(".git2")),
        (servo_home.clone(), workspace.join("moved-state")),
        (
            servo_home.join("sessions"),
            workspace.join("moved-sessions"),
        ),
    ]
    .into_iter()
    .map(|(from, to)| format!("mv {} {}", shell_quote(&from), shell_quote(&to)))
    .collect::<Vec<_>>();
    assert_protected_actions_denied(&executor, &workspace, &renames).await;

    assert_eq!(
        std::fs::read_to_string(workspace.join(".git")).expect("pointer"),
        pointer
    );
    assert_eq!(
        std::fs::read_to_string(gitdir.join("commondir")).expect("commondir"),
        commondir
    );
    assert!(servo_home.is_dir());
    assert!(servo_home.join("sessions").is_dir());
    assert!(!workspace.join("moved-state").exists());
    assert!(!workspace.join("moved-sessions").exists());
    assert_eq!(
        std::fs::read_to_string(servo_home.join("config.json")).expect("servo config"),
        "{}"
    );

    let (status, output) = run(
        &executor,
        &workspace,
        "/bin/sh",
        &[
            "-c",
            "echo workspace > out.txt && echo scratch > \"$1\" && cat out.txt",
            "sh",
            &session.join("tmp/scratch.txt").to_string_lossy(),
        ],
        Vec::new(),
    )
    .await;
    assert!(
        status.success(),
        "writable workspace and own session should remain writable: {output}"
    );
    assert_eq!(output, "workspace\n");
    assert!(workspace.join("out.txt").exists());
    assert!(session.join("tmp/scratch.txt").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_allows_signals_only_to_same_sandbox_processes() {
    let dir = home_scratch("signal");
    let root = dir.path().to_path_buf();
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).expect("workspace");
    let executor = MacosExecutorFactory
        .create(
            &ExecutorContext::new(workspace.clone(), None, None, None, root.clone())
                .with_read_deny(Vec::new()),
        )
        .expect("executor");
    let (status, output) = run(
            &executor,
            &workspace,
            "/bin/sh",
            &[
                "-c",
                "sleep 2 & child=$!; kill \"$child\"; status=$?; kill -9 \"$child\" 2>/dev/null; echo $status",
            ],
            Vec::new(),
        )
        .await;
    assert!(status.success(), "{output}");
    assert_eq!(
        output.trim(),
        "0",
        "signal to same-sandbox child failed: {output}"
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_allows_only_the_dispatcher_unix_socket() {
    use std::os::unix::net::UnixListener;
    let dir = home_scratch("dispatcher");
    let root = dir.path().to_path_buf();
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).expect("workspace");
    let dispatcher = root.join("dispatcher.sock");
    let blocked = root.join("blocked.sock");
    let listener = UnixListener::bind(&dispatcher).expect("dispatcher socket");
    listener.set_nonblocking(true).expect("nonblocking");
    let blocked_listener = UnixListener::bind(&blocked).expect("blocked socket");
    blocked_listener.set_nonblocking(true).expect("nonblocking");
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    // macOS hands an accepted socket the listener's nonblocking
                    // flag, so a read before the request arrives would fail.
                    stream.set_nonblocking(false).expect("a blocking stream");
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .expect("timeout");
                    let mut request = [0_u8; 4];
                    stream.read_exact(&mut request).expect("read request");
                    assert_eq!(&request, b"ping");
                    stream.write_all(b"pong").expect("write response");
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept: {error}"),
            }
        }
        panic!("dispatcher socket was never reached");
    });
    let executor = MacosExecutorFactory
        .create(
            &ExecutorContext::new(workspace.clone(), None, None, None, root.clone())
                .with_read_deny(Vec::new()),
        )
        .expect("executor");
    let env = vec![(
        "SERVO_SOCKET".to_owned(),
        dispatcher.to_string_lossy().into_owned(),
    )];
    let (status, output) = run(
        &executor,
        &workspace,
        "/bin/sh",
        &["-c", "printf ping | /usr/bin/nc -U \"$SERVO_SOCKET\""],
        env,
    )
    .await;
    assert!(status.success(), "dispatcher socket denied: {output}");
    assert_eq!(output, "pong");
    server.join().expect("server thread");

    let blocked_env = vec![(
        "SERVO_SOCKET".to_owned(),
        dispatcher.to_string_lossy().into_owned(),
    )];
    let (status, output) = run(
        &executor,
        &workspace,
        "/bin/sh",
        &[
            "-c",
            &format!("printf ping | /usr/bin/nc -U {}", blocked.to_string_lossy()),
        ],
        blocked_env,
    )
    .await;
    assert!(
        !status.success(),
        "arbitrary unix socket should be denied: {output}"
    );
    assert!(blocked_listener.accept().is_err());
}

/// Whoever reaches a session's connection can approve commands, so a command must not,
/// although the socket is in the same folder as the one it runs hosted commands over.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_never_reaches_a_sessions_connection_in_any_network_mode() {
    use std::os::unix::net::UnixListener;
    for mode in [NetworkMode::Off, NetworkMode::Allowlist, NetworkMode::Open] {
        let dir = home_scratch(&format!("connection-{}", mode.as_str()));
        let root = dir.path().to_path_buf();
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace");
        let dispatcher = root.join("d.sock");
        let _dispatcher = UnixListener::bind(&dispatcher).expect("dispatcher socket");
        let connection = root.join("c.sock");
        let host = UnixListener::bind(&connection).expect("connection socket");
        host.set_nonblocking(true).expect("nonblocking");
        let executor = MacosExecutorFactory
            .create(
                &ExecutorContext::new(workspace.clone(), None, None, None, root.clone())
                    .with_read_deny(Vec::new())
                    .with_policy(NetworkPolicy::default().with_mode(mode)),
            )
            .expect("executor");
        let env = vec![(
            "SERVO_SOCKET".to_owned(),
            dispatcher.to_string_lossy().into_owned(),
        )];
        let reach = format!("printf hi | /usr/bin/nc -w 2 -U '{}'", connection.display());
        let (status, output) = run(&executor, &workspace, "/bin/sh", &["-c", &reach], env).await;
        assert!(!status.success(), "{mode:?} let it connect: {output}");
        assert!(host.accept().is_err(), "{mode:?}: nobody arrived");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_routes_allowlisted_egress_through_the_broker_and_audits_denials() {
    let dir = home_scratch("broker");
    let root = dir.path().to_path_buf();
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
                    // As in the broker: macOS hands an accepted socket the
                    // listener's nonblocking flag, which a read timeout ignores.
                    connection
                        .set_nonblocking(false)
                        .expect("a blocking stream");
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
        .create(
            &ExecutorContext::new(workspace.clone(), None, None, None, std::env::temp_dir())
                .with_read_deny(Vec::new())
                .with_policy(policy)
                .with_audit_path(Some(audit_path.clone())),
        )
        .expect("executor");
    let posture = executor.posture();
    let broker = posture.egress_broker.expect("broker address");
    assert_eq!(posture.network.mode, NetworkMode::Allowlist);
    assert_eq!(
        posture.network.allow,
        vec![HostPort::parse(&allow_rule).expect("rule")]
    );

    let (status, env_output) = run(&executor, &workspace, "/usr/bin/env", &[], Vec::new()).await;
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
        !env_output
            .lines()
            .any(|line| line.starts_with("NO_PROXY=") || line.starts_with("no_proxy=")),
        "NO_PROXY must not be injected or inherited: {env_output}"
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
}

#[test]
fn layout_separates_user_home_from_servo_home() {
    let dir = home_scratch("layout");
    let root = dir.path().to_path_buf();
    let home = root.join("home");
    let servo_home = root.join("state");
    let workspace = root.join("workspace");
    let temp = root.join("temp");
    let session = servo_home.join("sessions/mine");
    for dir in [
        &home,
        &servo_home,
        &workspace,
        &temp,
        &session,
        &session.join("tmp"),
        &home.join(".ssh"),
        &home.join(".gnupg"),
        &home.join("Library/Keychains"),
        &servo_home.join("sessions"),
        &servo_home.join("deleted"),
    ] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    for file in ["config.json", "secrets.json", "credentials.json"] {
        std::fs::write(servo_home.join(file), "{}").expect("file");
    }
    let context = ExecutorContext::new(
        workspace.clone(),
        Some(home.clone()),
        Some(servo_home.clone()),
        None,
        temp.clone(),
    )
    .with_session_dir(Some(session.clone()))
    .with_read_deny(Vec::new());
    let layout = Layout::from_context(&context);
    let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
    for relative in [".ssh", ".gnupg", "Library/Keychains"] {
        assert!(
            layout.protected.contains(&canonical(&home.join(relative))),
            "missing user-home protection for {relative}: {:?}",
            layout.protected
        );
    }
    for relative in ["secrets.json", "credentials.json", "deleted"] {
        assert!(
            layout
                .protected
                .contains(&canonical(&servo_home.join(relative))),
            "missing servo-home protection for {relative}: {:?}",
            layout.protected
        );
    }
    for relative in ["config.json", "sessions", "logs", "history", "plugins"] {
        let path = canonical(&servo_home).join(relative);
        assert!(layout.readable.contains(&path), "{:?}", layout.readable);
        assert!(!layout.protected.contains(&path), "{:?}", layout.protected);
        assert!(layout.write_denied_entries.contains(&path), "{relative}");
    }
    assert!(!layout.readable.contains(&home.join(".servo/config.json")));
    // It is readable, and need not be there yet.
    let agents = canonical(&home).join("Library/LaunchAgents");
    assert!(
        layout.write_denied.contains(&agents),
        "{:?}",
        layout.write_denied
    );
    assert!(layout.write_denied_entries.contains(&agents));
    assert!(!layout.protected.contains(&agents));
    for path in [&workspace, &temp, &session.join("tmp")] {
        assert!(layout.writable.contains(&canonical(path)));
    }
    assert!(!layout.writable.contains(&canonical(&session)));
    assert!(
        layout.write_denied.contains(&canonical(&servo_home)),
        "the whole servo home is write-denied: {:?}",
        layout.write_denied
    );
    for name in [
        "blobs",
        "jobs",
        "outputs",
        "run",
        "bin",
        "plugins",
        "meta.json",
        "meta.json.tmp",
        "events.jsonl",
        "lock",
        "turn.lock",
        "dropped",
        "dropped.tmp",
        "reaped",
        "reaped.tmp",
        "unsaved",
        "storage.json",
    ] {
        let path = canonical(&session).join(name);
        assert!(
            layout.write_denied.contains(&path),
            "host-owned session state should deny writes: {} in {:?}",
            path.display(),
            layout.write_denied
        );
        assert!(
            layout.write_denied_entries.contains(&path),
            "host-owned session entry should be non-replaceable: {} in {:?}",
            path.display(),
            layout.write_denied_entries
        );
    }
    assert!(layout.write_denied_entries.contains(&canonical(&session)));
    assert!(
        !layout
            .write_denied
            .contains(&canonical(&servo_home).join("logs"))
    );
    let mut patterns = git_write_patterns(&workspace);
    patterns.extend(project_file_pattern(&workspace));
    assert_eq!(layout.write_denied_patterns, patterns);
}

#[test]
fn layout_never_makes_shared_or_overlapping_paths_a_scratch_root() {
    let dir = home_scratch("layout-temp-guard");
    let root = dir.path().to_path_buf();
    let home = root.join("home");
    let servo_home = root.join("state");
    let workspace = root.join("workspace");
    let session = servo_home.join("sessions/mine");
    let session_tmp = session.join("tmp");
    for dir in [&home, &servo_home, &workspace, &session, &session_tmp] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    let context = |temp: PathBuf| {
        ExecutorContext::new(
            workspace.clone(),
            Some(home.clone()),
            Some(servo_home.clone()),
            None,
            temp,
        )
        .with_session_dir(Some(session.clone()))
        .with_read_deny(Vec::new())
    };
    let expected_scratch = normalized(&session_tmp);
    for temp in [
        std::env::temp_dir(),
        std::env::temp_dir().join("servo-501"),
        home.clone(),
        servo_home.clone(),
        workspace.clone(),
        root.clone(),
    ] {
        let layout = Layout::from_context(&context(temp.clone()));
        let candidates: Vec<PathBuf> = [temp.clone(), std::env::temp_dir().join("servo-501")]
            .into_iter()
            .map(|path| normalized(&path))
            .collect();
        for candidate in candidates {
            if candidate == expected_scratch {
                continue;
            }
            assert!(
                !layout.scratch.contains(&candidate),
                "{} must not be a scratch root: {:?}",
                candidate.display(),
                layout.scratch
            );
        }
    }
    assert_eq!(
        Layout::from_context(&context(root.join("private-temp"))).scratch,
        ["plan", "scratch", "tmp"]
            .map(|name| session.join(name))
            .into_iter()
            .chain([root.join("private-temp")])
            .map(|path| normalized(&path))
            .collect::<Vec<_>>()
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    );
}

#[test]
fn layout_rejects_a_session_scratch_that_escapes_through_a_symlink() {
    let dir = home_scratch("layout-tmp-symlink");
    let root = dir.path().to_path_buf();
    let home = root.join("home");
    let servo_home = root.join("state");
    let workspace = root.join("workspace");
    let session = servo_home.join("sessions/mine");
    let target = servo_home.join("logs");
    for dir in [&home, &servo_home, &workspace, &session, &target] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    std::os::unix::fs::symlink(&target, session.join("tmp")).expect("symlink");
    let layout = Layout::from_context(
        &ExecutorContext::new(
            workspace.clone(),
            Some(home),
            Some(servo_home),
            None,
            root.join("temp"),
        )
        .with_session_dir(Some(session.clone()))
        .with_read_deny(Vec::new()),
    );
    assert!(!layout.scratch.is_empty(), "fallback temp is valid");
    assert!(
        !layout.scratch.contains(&normalized(&session.join("tmp"))),
        "symlinked scratch must not be writable: {:?}",
        layout.scratch
    );
    assert!(layout.scratch.contains(&normalized(&root.join("temp"))));
}

#[test]
fn layout_falls_back_to_servo_state_under_user_home() {
    let dir = home_scratch("layout-fallback");
    let root = dir.path().to_path_buf();
    let home = root.join("home");
    let workspace = root.join("workspace");
    let temp = root.join("temp");
    let session = home.join(".servo/sessions/mine");
    for dir in [&home.join(".servo/sessions"), &session, &workspace, &temp] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    std::fs::write(home.join(".servo/config.json"), "{}").expect("file");
    let context = ExecutorContext::new(
        workspace.clone(),
        Some(home.clone()),
        None,
        None,
        temp.clone(),
    )
    .with_session_dir(Some(session.clone()))
    .with_read_deny(Vec::new());
    let layout = Layout::from_context(&context);
    let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
    assert!(
        layout
            .readable
            .contains(&canonical(&home.join(".servo/config.json")))
    );
    assert!(
        layout
            .readable
            .contains(&canonical(&home.join(".servo/sessions")))
    );
    assert!(
        layout
            .readable
            .contains(&canonical(&home.join(".servo")).join("logs"))
    );
    assert!(
        !layout
            .write_denied
            .contains(&canonical(&home.join(".servo")).join("logs"))
    );
}

/// A command may read the cached prices, as `servo usage` does, but may not
/// rewrite them or swap the folder for another: with the servo home inside the
/// workspace, a zeroed price would zero a spend cap.
#[test]
fn layout_denies_writes_to_the_price_cache_and_pins_its_entries_but_leaves_it_readable() {
    let dir = home_scratch("layout-cache");
    let root = dir.path().to_path_buf();
    let servo_home = root.join("state");
    let workspace = root.join("workspace");
    let temp = root.join("temp");
    for dir in [&servo_home, &workspace, &temp] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    let context = |servo_home: Option<PathBuf>| {
        ExecutorContext::new(workspace.clone(), None, servo_home, None, temp.clone())
            .with_read_deny(Vec::new())
    };

    let layout = Layout::from_context(&context(Some(servo_home.clone())));

    let canonical_home = std::fs::canonicalize(&servo_home).expect("canonical home");
    let cache = canonical_home.join("cache");
    assert!(
        layout.write_denied.contains(&canonical_home),
        "the whole servo home is write-denied: {:?}",
        layout.write_denied
    );
    assert!(
        layout.write_denied_entries.contains(&canonical_home),
        "{} must not be renamed or replaced: {:?}",
        canonical_home.display(),
        layout.write_denied_entries
    );
    assert!(
        !layout.protected.contains(&cache),
        "reads stay allowed: {:?}",
        layout.protected
    );

    let none = Layout::from_context(&context(None));
    assert!(
        none.write_denied
            .iter()
            .all(|path| !path.ends_with("cache")),
        "no servo home, no cache to name: {:?}",
        none.write_denied
    );
}

#[test]
fn layout_protects_absent_paths_history_config_and_git_metadata() {
    let dir = home_scratch("layout-protected");
    let root = dir.path().to_path_buf();
    let home = root.join("home");
    let servo_home = root.join("state");
    let workspace = root.join("workspace");
    let temp = root.join("temp");
    let session = servo_home.join("sessions/mine");
    let custom_config = root.join("custom/config.toml");
    for dir in [&home, &workspace, &temp, &session, &session.join("tmp")] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    std::fs::create_dir_all(workspace.join(".git/hooks")).expect("git dir");
    std::fs::create_dir_all(workspace.join(".git/modules/sub/hooks")).expect("modules dir");
    std::fs::create_dir_all(workspace.join("nested/.git/hooks")).expect("nested git dir");
    std::fs::create_dir_all(root.join("store/worktrees/wt/hooks")).expect("worktree dir");
    std::fs::create_dir_all(root.join("store/main/.git/hooks")).expect("common dir");
    for dir in [
        workspace.join(".git"),
        root.join("store/main/.git"),
        root.join("store/worktrees/wt"),
    ] {
        for name in ["config", "config.worktree"] {
            std::fs::write(dir.join(name), "[core]\n").expect("git config");
        }
    }
    std::fs::write(root.join("store/main/.git/commondir"), "../..\n").expect("commondir");
    std::fs::write(workspace.join(".git/commondir"), "../..\n").expect("workspace commondir");
    let worktree = root.join("worktree");
    std::fs::create_dir_all(&worktree).expect("worktree workspace");
    std::fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", root.join("store/worktrees/wt").display()),
    )
    .expect("gitdir file");
    std::fs::write(
        root.join("store/worktrees/wt/commondir"),
        format!("{}\n", root.join("store/main/.git").display()),
    )
    .expect("commondir");
    let context = ExecutorContext::new(
        workspace.clone(),
        Some(home.clone()),
        Some(servo_home.clone()),
        Some(custom_config.clone()),
        temp.clone(),
    )
    .with_session_dir(Some(session.clone()))
    .with_read_deny(Vec::new());
    let layout = Layout::from_context(&context);
    let canonical_root = std::fs::canonicalize(&root).expect("canonical root");
    for path in [
        canonical_root.join("home/.ssh"),
        canonical_root.join("home/.gnupg"),
        canonical_root.join("home/Library/Keychains"),
        canonical_root.join("state/run"),
    ] {
        assert!(
            layout.protected.contains(&path),
            "absent or configured path should be protected: {} in {:?}",
            path.display(),
            layout.protected
        );
    }
    for path in [
        canonical_root.join("state/history"),
        canonical_root.join("custom/config.toml"),
    ] {
        assert!(layout.readable.contains(&path), "{:?}", layout.readable);
        assert!(
            layout.write_denied_entries.contains(&path),
            "{}",
            path.display()
        );
    }
    assert!(
        layout
            .write_denied
            .contains(&canonical_root.join("custom/config.toml")),
        "it is outside the servo home, whose own deny does not cover it"
    );
    let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
    for path in [
        workspace.join(".git/config"),
        workspace.join(".git/config.worktree"),
        workspace.join(".git/hooks"),
        workspace.join(".git/commondir"),
    ] {
        assert!(
            layout.write_denied.contains(&canonical(&path)),
            "git metadata should deny writes: {} in {:?}",
            path.display(),
            layout.write_denied
        );
    }
    for path in [workspace.join(".git"), workspace.clone()] {
        assert!(
            layout.write_denied_entries.contains(&canonical(&path)),
            "git metadata ancestors should be non-replaceable: {} in {:?}",
            path.display(),
            layout.write_denied_entries
        );
    }
    for expected in [
        "(.*/)?[^/]*\\.git$",
        "(.*/)?[^/]*\\.git/(config\\.worktree|config|hooks|commondir)(/.*)?$",
        "(.*/)?[^/]*\\.git/modules/(.*/)?(config\\.worktree|config|hooks|commondir)(/.*)?$",
        "modules/(.*/)?(config\\.worktree|config|hooks|commondir)(/.*)?$",
    ] {
        let expected = any_case(expected);
        assert!(
            layout
                .write_denied_patterns
                .iter()
                .any(|pattern| pattern.ends_with(&expected)),
            "missing git metadata pattern ending with {expected}: {:?}",
            layout.write_denied_patterns
        );
    }
    let mut worktree_context = context;
    worktree_context.workspace = worktree.clone();
    let worktree_layout = Layout::from_context(&worktree_context);
    for path in [
        root.join("store/main/.git/config"),
        root.join("store/main/.git/config.worktree"),
        root.join("store/main/.git/hooks"),
        root.join("store/main/.git/commondir"),
        root.join("store/worktrees/wt/config"),
        root.join("store/worktrees/wt/config.worktree"),
        root.join("store/worktrees/wt/hooks"),
        root.join("store/worktrees/wt/commondir"),
    ] {
        assert!(
            worktree_layout.write_denied.contains(&canonical(&path)),
            "worktree git metadata should deny writes: {} in {:?}",
            path.display(),
            worktree_layout.write_denied
        );
    }

    let worktree_context = ExecutorContext::new(
        worktree.clone(),
        Some(home.clone()),
        Some(servo_home.clone()),
        None,
        temp.clone(),
    )
    .with_session_dir(Some(session.clone()))
    .with_read_deny(Vec::new());
    let worktree_layout = Layout::from_context(&worktree_context);
    for path in [
        root.join("store/main/.git/config"),
        root.join("store/main/.git/hooks"),
        root.join("store/worktrees/wt/config"),
        root.join("store/worktrees/wt/config.worktree"),
        root.join("store/worktrees/wt/hooks"),
    ] {
        assert!(
            worktree_layout.write_denied.contains(&canonical(&path)),
            "worktree git metadata should deny writes: {} in {:?}",
            path.display(),
            worktree_layout.write_denied
        );
    }
}

#[test]
fn profile_orders_writable_allow_before_protected_denies_and_guard_deny_last() {
    let home = PathBuf::from("/Users/me");
    let own_session = home.join(".servo/sessions/mine");
    let logs = home.join(".servo/logs");
    let events = own_session.join("events.jsonl");
    let pattern = "^/work/(.*/)?[^/]*\\.git$";
    let rendered = Profile {
        layout: Layout {
            writable: vec![home.clone(), PathBuf::from("/work")],
            protected: vec![
                home.join(".ssh"),
                home.join(".servo/sessions"),
                logs.clone(),
            ],
            read_deny: Vec::new(),
            readable: Vec::new(),
            readable_locks: Vec::new(),
            ssh: None,
            passages: crate::passages::Passages::default(),
            here_documents: None,
            caches: crate::caches::Caches::default(),
            own_session: Some(own_session.clone()),
            redirected: None,
            own_folder: None,
            opened: Vec::new(),
            plugin_caches: None,
            scratch: vec![own_session.join("tmp")],
            write_denied: vec![own_session.join("run"), events.clone()],
            write_denied_entries: vec![own_session.clone(), events.clone()],
            write_denied_patterns: vec![pattern.to_owned()],
            locks: Vec::new(),
            only: None,
        },
        policy: policy(NetworkMode::Allowlist, &["example.com"], &[]),
        broker_port: Some(1234),
    }
    .render(None, "servo-t-0", None, Own::default());
    let lines: Vec<&str> = rendered.lines().collect();
    let index = |line: &str| {
        lines
            .iter()
            .position(|candidate| *candidate == line)
            .unwrap_or_else(|| panic!("missing rule {line}\n{rendered}"))
    };
    let mandatory = |path: &Path, verb: &str| {
        format!(
            "({verb} (subpath {}) (with message \"servo-t-0\"))",
            quote(path.to_str().expect("path"))
        )
    };
    let home_write = index(&format!(
        "(allow file-write* (subpath {}))",
        quote(home.to_str().expect("home"))
    ));
    let ssh_read_deny = index(&mandatory(&home.join(".ssh"), "deny file-read*"));
    let ssh_write_deny = index(&mandatory(&home.join(".ssh"), "deny file-write*"));
    let sessions_read_deny = index(&mandatory(&home.join(".servo/sessions"), "deny file-read*"));
    let sessions_write_deny = index(&mandatory(
        &home.join(".servo/sessions"),
        "deny file-write*",
    ));
    let own_read_allow = index(&format!(
        "(allow file-read* (subpath {}))",
        quote(own_session.to_str().expect("session"))
    ));
    let scratch_write = index(&format!(
        "(allow file-write* file-link (subpath {}))",
        quote(own_session.join("tmp").to_str().expect("scratch"))
    ));
    let guard_deny = index(&mandatory(
        &own_session.join("run"),
        "deny file-write* file-link",
    ));
    let logs_read_deny = index(&mandatory(&logs, "deny file-read*"));
    let entry_deny = index(&format!(
        "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
        quote(own_session.to_str().expect("session"))
    ));
    let events_deny = index(&format!(
        "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
        quote(events.to_str().expect("events"))
    ));
    let pattern_deny = index(&format!(
        "(deny file-write* (regex {}) (with message \"servo-t-0\"))",
        quote(pattern)
    ));
    assert!(home_write < ssh_read_deny, "{rendered}");
    assert!(home_write < ssh_write_deny, "{rendered}");
    assert!(home_write < sessions_read_deny, "{rendered}");
    assert!(home_write < sessions_write_deny, "{rendered}");
    assert!(home_write < logs_read_deny, "{rendered}");
    assert!(ssh_read_deny < own_read_allow, "{rendered}");
    assert!(sessions_read_deny < own_read_allow, "{rendered}");
    assert!(logs_read_deny < own_read_allow, "{rendered}");
    assert!(ssh_write_deny < scratch_write, "{rendered}");
    assert!(sessions_write_deny < scratch_write, "{rendered}");
    assert!(guard_deny < entry_deny, "{rendered}");
    assert!(entry_deny < events_deny, "{rendered}");
    assert!(events_deny < scratch_write, "{rendered}");
    assert!(scratch_write < pattern_deny, "{rendered}");
    assert_eq!(
        lines
            .iter()
            .filter(|line| {
                line.starts_with("(allow file-write*")
                    && line.contains(&format!(
                        "(subpath {})",
                        quote(own_session.to_str().expect("session"))
                    ))
            })
            .count(),
        0,
        "the own session itself must not be writable outside its scratch\n{rendered}"
    );
}

#[test]
fn profile_denies_writes_to_the_dispatcher_socket_and_shared_temp_fallback_directory() {
    let rendered = |socket: &str| {
        Profile {
            layout: Layout {
                writable: Vec::new(),
                protected: Vec::new(),
                read_deny: Vec::new(),
                readable: Vec::new(),
                readable_locks: Vec::new(),
                ssh: None,
                passages: crate::passages::Passages::default(),
                here_documents: None,
                caches: crate::caches::Caches::default(),
                own_session: None,
                redirected: None,
                own_folder: None,
                opened: Vec::new(),
                plugin_caches: None,
                scratch: Vec::new(),
                write_denied: Vec::new(),
                write_denied_entries: Vec::new(),
                write_denied_patterns: Vec::new(),
                locks: Vec::new(),
                only: None,
            },
            policy: policy(NetworkMode::Off, &[], &[]),
            broker_port: None,
        }
        .render(Some(socket), "servo-t-0", None, Own::default())
    };
    let socket = "/private/tmp/servo-501/dispatcher.sock";
    let parent = "/private/tmp/servo-501";
    let text = rendered(socket);
    let literal_socket = format!(
        "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
        quote(socket)
    );
    let subpath_parent = format!(
        "(deny file-write* (subpath {}) (with message \"servo-t-0\"))",
        quote(parent)
    );
    let literal_parent = format!(
        "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
        quote(parent)
    );
    let connect = format!(
        "(allow network-outbound (remote unix-socket (path {})))",
        quote(socket)
    );
    let lines: Vec<&str> = text.lines().collect();
    for rule in [&subpath_parent, &literal_parent, &literal_socket, &connect] {
        assert!(lines.contains(&rule.as_str()), "missing {rule}\n{text}");
    }
    assert!(
        lines.iter().position(|line| *line == subpath_parent)
            < lines.iter().position(|line| *line == connect),
        "{text}"
    );
    let primary = rendered("/Users/me/.servo/run/servo-501/dispatcher.sock");
    assert!(primary.contains(&format!(
        "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
        quote("/Users/me/.servo/run/servo-501/dispatcher.sock")
    )));
    assert!(
        !primary.contains(&format!(
            "(deny file-write* (subpath {}) (with message \"servo-t-0\"))",
            quote("/Users/me/.servo/run/servo-501")
        )),
        "only a shared-temp socket parent is write-denied as a subtree: {primary}"
    );
}

#[test]
fn open_network_mode_with_deny_rules_is_refused_before_starting() {
    let dir = home_scratch("open-deny");
    let workspace = dir.path().to_path_buf();
    let mut context = ExecutorContext::new(&workspace, None, None, None, std::env::temp_dir());
    context.home = None;
    context.servo_home = None;
    context.policy = policy(NetworkMode::Open, &[], &["blocked.test"]);
    let created = match MacosExecutorFactory.create(&context) {
        Err(error) => error,
        Ok(_) => panic!("open mode with deny rules should not create an executor"),
    };
    assert!(
        matches!(
            &created,
            Error::Invalid(message)
                if message.contains("open") && message.contains("allowlist")
        ),
        "{created:?}"
    );
    let posture = match MacosExecutorFactory.posture(&context) {
        Err(error) => error,
        Ok(_) => panic!("open mode with deny rules should not report a posture"),
    };
    assert!(matches!(posture, Error::Invalid(_)), "{posture:?}");
    let broker = match Broker::start(context.policy.clone(), None, None, None, None) {
        Err(error) => error,
        Ok(_) => panic!("open mode with deny rules should not start a broker"),
    };
    assert!(matches!(broker, Error::Invalid(_)), "{broker:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn factory_posture_reports_paths_and_network_without_starting_the_broker() {
    let dir = home_scratch("posture");
    let root = dir.path().to_path_buf();
    let workspace = root.join("workspace");
    let home = root.join("home");
    let servo_home = root.join("state");
    let session = servo_home.join("sessions/mine");
    for dir in [
        &workspace,
        &home.join(".ssh"),
        &servo_home,
        &session,
        &session.join("tmp"),
    ] {
        std::fs::create_dir_all(dir).expect("dir");
    }
    std::fs::write(servo_home.join("config.json"), "{}").expect("file");
    let audit_path = servo_home.join("logs/network-denials.jsonl");
    let mut context = ExecutorContext::new(
        workspace.clone(),
        Some(home.clone()),
        Some(servo_home.clone()),
        None,
        std::env::temp_dir(),
    )
    .with_session_dir(Some(session.clone()))
    .with_read_deny(Vec::new())
    .with_policy(policy(NetworkMode::Allowlist, &["example.com"], &[]))
    .with_audit_path(Some(audit_path.clone()));
    let posture = MacosExecutorFactory.posture(&context).expect("posture");
    assert_eq!(posture.executor, "macos");
    assert!(posture.available);
    assert!(posture.sandboxed);
    assert_eq!(posture.summary, SUMMARY);
    assert!(posture.workspace.is_none());
    assert_eq!(
        posture.egress_broker.as_deref(),
        Some("per-session loopback")
    );
    assert_eq!(posture.network.mode, NetworkMode::Allowlist);
    assert!(posture.hosted_boundary_outside_containment);
    assert_eq!(posture.escalation_grants, 0);
    let canonical = |path: &Path| std::fs::canonicalize(path).expect("canonical");
    assert!(posture.writable_paths.contains(&canonical(&workspace)));
    assert!(
        posture
            .writable_paths
            .contains(&canonical(&session.join("tmp")))
    );
    assert!(!posture.writable_paths.contains(&canonical(&session)));
    assert!(
        posture
            .protected_paths
            .contains(&canonical(&home.join(".ssh")))
    );
    assert!(
        !posture
            .protected_paths
            .contains(&canonical(&servo_home.join("config.json")))
    );
    assert!(!canonical(&servo_home).join("logs").exists());
    assert!(!audit_path.exists());

    context.policy = policy(NetworkMode::Off, &[], &[]);
    let off = MacosExecutorFactory.posture(&context).expect("off posture");
    assert_eq!(off.network.mode, NetworkMode::Off);
    assert!(off.egress_broker.is_none());

    context.policy = policy(NetworkMode::Open, &[], &[]);
    let open = MacosExecutorFactory
        .posture(&context)
        .expect("open posture");
    assert_eq!(open.network.mode, NetworkMode::Open);
    assert!(open.egress_broker.is_none());
}

#[cfg(unix)]
#[test]
fn audit_refuses_symlinks_and_uses_private_permissions() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let root = std::env::temp_dir().join(format!("servo-audit-secure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let logs = root.join("private/logs");
    std::fs::create_dir_all(&logs).expect("logs");
    let victim = root.join("victim.txt");
    std::fs::write(&victim, "original").expect("victim");
    let link = logs.join("network-denials.jsonl");
    symlink(&victim, &link).expect("symlink");
    let audit = Audit {
        path: Some(link.clone()),
        sink: None,
        session_id: None,
        redactor: None,
    };
    audit.record("blocked.test", 443, "not on allowlist", None);
    assert_eq!(
        std::fs::read_to_string(&victim).expect("victim"),
        "original"
    );
    assert!(
        std::fs::symlink_metadata(&link)
            .expect("metadata")
            .file_type()
            .is_symlink()
    );

    let nested = root.join("fresh/logs/network-denials.jsonl");
    let audit = Audit {
        path: Some(nested.clone()),
        sink: None,
        session_id: None,
        redactor: None,
    };
    audit.record("blocked.test", 443, "not on allowlist", Some("call-1"));
    let dir = nested.parent().expect("parent");
    let dir_mode = std::fs::metadata(dir)
        .expect("dir metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700, "audit directory must be private");
    let file_mode = std::fs::metadata(&nested)
        .expect("file metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(file_mode, 0o600, "audit file must be private");
    let text = std::fs::read_to_string(&nested).expect("audit");
    assert!(text.contains("\"host\":\"blocked.test\""), "{text}");
    assert!(text.contains("\"command_id\":\"call-1\""), "{text}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A command can read the record, and whoever reads a file can lock it.
#[test]
fn a_denial_is_told_and_written_down_whoever_has_the_record_locked() {
    let root = tempfile::tempdir().expect("a folder");
    let path = root.path().join("network-denials.jsonl");
    std::fs::write(&path, "").expect("a record");
    let reader = std::fs::File::open(&path).expect("opens");
    reader.lock().expect("locks");
    let captured = Arc::new(Captured::default());
    let audit = Audit {
        path: Some(path.clone()),
        sink: Some(captured.clone()),
        session_id: None,
        redactor: None,
    };
    audit.record("first.test", 443, "not on allowlist", None);
    let text = std::fs::read_to_string(&path).expect("a record");
    assert_eq!(text.lines().count(), 1, "{text}");

    // Another Servo that hangs holds nobody up for long, and the session hears of it all the
    // same.
    let other = std::fs::File::create(servo_agent_plugin_sdk::lock_beside(&path)).expect("opens");
    other.lock().expect("locks");
    let started = Instant::now();
    audit.record("second.test", 443, "not on allowlist", None);
    assert!(started.elapsed() < Duration::from_secs(5));
    let told = captured.0.lock().expect("captured");
    let hosts: Vec<_> = told.iter().map(|denial| denial.host.as_str()).collect();
    assert_eq!(hosts, ["first.test", "second.test"]);
}

#[test]
fn a_full_audit_file_is_kept_once_and_a_new_one_begun() {
    let root = tempfile::tempdir().expect("a folder");
    let path = root.path().join("network-denials.jsonl");
    let audit = Audit {
        path: Some(path.clone()),
        sink: None,
        session_id: None,
        redactor: None,
    };
    let host = |path: &Path| std::fs::read_to_string(path).expect("a record");
    for round in ["first.test", "second.test"] {
        audit.record(round, 443, "not on allowlist", None);
        let file = std::fs::OpenOptions::new().write(true).open(&path);
        file.and_then(|file| file.set_len(FILE_LIMIT))
            .expect("a full file");
        // Several sessions find it full at once, and one of them moves it.
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| audit.record("after.test", 443, "not on allowlist", None));
            }
        });
        assert!(host(&earlier(&path)).contains(round));
        assert_eq!(host(&path).lines().count(), 8);
    }
}

struct FakeRedactor;

impl TextRedactor for FakeRedactor {
    fn redact(&self, text: &str) -> String {
        text.replace("secret.test", "redacted.test")
            .replace("secret-token", "redacted-token")
    }
}

#[derive(Default)]
struct CapturedWarnings(Mutex<Vec<String>>);

impl AuditSink for CapturedWarnings {
    fn record(&self, _denial: &NetworkDenial) {}

    fn warning(&self, message: &str) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(message.to_owned());
    }
}

#[test]
fn audit_redacts_denied_hosts_in_file_and_sink() {
    let root = std::env::temp_dir().join(format!("servo-audit-redact-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("network-denials.jsonl");
    let captured = Arc::new(Captured::default());
    let audit = Audit {
        path: Some(path.clone()),
        sink: Some(captured.clone()),
        session_id: Some(SessionId::new("01SESSION")),
        redactor: Some(Arc::new(FakeRedactor)),
    };
    audit.record(
        "api.secret.test",
        443,
        "redirect to secret-token",
        Some("call-secret-token"),
    );
    let text = std::fs::read_to_string(&path).expect("audit line");
    assert!(text.contains("\"host\":\"api.redacted.test\""), "{text}");
    assert!(
        text.contains("\"reason\":\"redirect to redacted-token\""),
        "{text}"
    );
    assert!(
        text.contains("\"command_id\":\"call-redacted-token\""),
        "{text}"
    );
    assert!(
        !text.contains("secret.test") && !text.contains("secret-token"),
        "{text}"
    );
    let events = captured.0.lock().expect("captured");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].host, "api.redacted.test");
    assert_eq!(events[0].port, 443);
    assert_eq!(events[0].reason, "redirect to redacted-token");
    assert_eq!(events[0].command_id.as_deref(), Some("call-redacted-token"));
    drop(events);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn audit_reports_a_redacted_warning_when_the_file_cannot_be_appended() {
    let root = std::env::temp_dir().join(format!("servo-audit-warning-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("root");
    let captured = Arc::new(Captured::default());
    let warnings = Arc::new(CapturedWarnings::default());
    let audit = Audit {
        path: Some(root.clone()),
        sink: Some(captured.clone()),
        session_id: None,
        redactor: Some(Arc::new(FakeRedactor)),
    };
    audit.record("secret.test", 443, "not on allowlist", Some("call-1"));
    let recorded = captured.0.lock().expect("captured");
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].host, "redacted.test");
    drop(recorded);
    assert!(warnings.0.lock().expect("warnings").is_empty());

    #[derive(Clone)]
    struct Both(Arc<Captured>, Arc<CapturedWarnings>);
    impl AuditSink for Both {
        fn record(&self, denial: &NetworkDenial) {
            self.0.record(denial);
        }
        fn warning(&self, message: &str) {
            self.1.warning(message);
        }
    }
    let audit = Audit {
        path: Some(root.clone()),
        sink: Some(Arc::new(Both(captured.clone(), warnings.clone()))),
        session_id: None,
        redactor: Some(Arc::new(FakeRedactor)),
    };
    audit.record("secret.test", 443, "not on allowlist", Some("call-1"));
    let messages = warnings.0.lock().expect("warnings");
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].contains("could not write sandbox network audit"),
        "{messages:?}"
    );
    assert!(!messages[0].contains("secret.test"), "{messages:?}");
    drop(messages);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn broker_refuses_connect_when_deny_rules_cannot_be_enforced_on_a_tunnel() {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
    upstream.set_nonblocking(true).expect("nonblocking");
    let port = upstream.local_addr().expect("addr").port();
    let rule = format!("localhost:{port}");
    let captured = Arc::new(Captured::default());
    let broker = Broker::start(
        policy(NetworkMode::Allowlist, &[&rule], &["blocked.test"]),
        None,
        Some(captured.clone()),
        None,
        None,
    )
    .expect("broker starts");
    let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let header = auth(&broker);
    client
        .write_all(
            format!(
                "CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n\r\n"
            )
            .as_bytes(),
        )
        .expect("write");
    let mut response = String::new();
    client.read_to_string(&mut response).expect("read");
    assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
    let events = captured.0.lock().expect("captured");
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].host, "localhost");
    assert_eq!(events[0].port, port);
    assert_eq!(
        events[0].reason,
        "CONNECT cannot enforce hostname deny rules"
    );
    drop(events);
    match upstream.accept() {
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
        Ok(_) => panic!("broker connected upstream despite unenforceable deny rules"),
        Err(error) => panic!("upstream accept: {error}"),
    }
    broker.stop();
}

#[test]
fn broker_rewrites_host_header_and_rejects_denied_origin_form_host() {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
    let port = upstream.local_addr().expect("addr").port();
    let server = std::thread::spawn(move || {
        let (mut connection, _) = upstream.accept().expect("accept");
        connection
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        let mut raw = Vec::new();
        let mut buffer = [0_u8; 1024];
        while !raw.windows(4).any(|window| window == b"\r\n\r\n") {
            let n = connection.read(&mut buffer).expect("read request");
            assert!(n > 0);
            raw.extend_from_slice(&buffer[..n]);
        }
        let request = String::from_utf8_lossy(&raw).to_string();
        assert!(
            request.starts_with("GET /hello?x=1 HTTP/1.1\r\n"),
            "{request}"
        );
        assert_eq!(
            request
                .lines()
                .filter(|line| line.to_ascii_lowercase().starts_with("host:"))
                .count(),
            1,
            "{request}"
        );
        assert!(
            request.contains(&format!("Host: localhost:{port}\r\n")),
            "{request}"
        );
        assert!(!request.contains("denied.test"), "{request}");
        assert!(
            !request.to_ascii_lowercase().contains("proxy-authorization"),
            "{request}"
        );
        assert!(
            !request.to_ascii_lowercase().contains("proxy-connection"),
            "{request}"
        );
        assert!(request.contains("X-Keep: yes\r\n"), "{request}");
        connection
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .expect("write response");
    });
    let rule = format!("localhost:{port}");
    let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
    let header = auth(&broker);
    let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    client
            .write_all(
                format!(
                    "GET http://localhost:{port}/hello?x=1 HTTP/1.1\r\nHost: denied.test\r\n{header}\r\nProxy-Connection: keep-alive\r\nX-Keep: yes\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write");
    let mut response = String::new();
    client.read_to_string(&mut response).expect("read");
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(response.ends_with("ok"), "{response}");

    let mut denied = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    denied
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    denied
        .write_all(
            format!(
                "GET /secret HTTP/1.1\r\nHost: denied.test\r\n{header}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .expect("write");
    let mut denied_response = String::new();
    denied
        .read_to_string(&mut denied_response)
        .expect("read denied");
    assert!(
        denied_response.starts_with("HTTP/1.1 403 Forbidden"),
        "{denied_response}"
    );

    for request in [
        format!("GET / HTTP/1.1\r\n{header}\r\nConnection: close\r\n\r\n"),
        format!("GET / HTTP/1.1\r\nHost: bad host\r\n{header}\r\nConnection: close\r\n\r\n"),
    ] {
        let mut bad = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        bad.set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        bad.write_all(request.as_bytes()).expect("write");
        let mut bad_response = String::new();
        bad.read_to_string(&mut bad_response).expect("read bad");
        assert!(
            bad_response.starts_with("HTTP/1.1 400 Bad Request"),
            "{bad_response}"
        );
    }
    broker.stop();
    server.join().expect("upstream thread");
}

#[test]
fn broker_forwards_plain_http_body_across_reads_without_extra_delimiters() {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
    let port = upstream.local_addr().expect("addr").port();
    let body = vec![b'x'; 64 * 1024];
    let expected = body.clone();
    let server = std::thread::spawn(move || {
        let (mut connection, _) = upstream.accept().expect("accept");
        connection
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        let mut raw = Vec::new();
        let mut buffer = [0_u8; 4096];
        let split = loop {
            let n = connection.read(&mut buffer).expect("read request");
            assert!(n > 0);
            raw.extend_from_slice(&buffer[..n]);
            if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        assert!(head.starts_with("POST /upload HTTP/1.1\r\n"), "{head}");
        assert_eq!(head.matches("\r\n\r\n").count(), 1, "{head}");
        assert!(!head.contains("\r\n\r\n\r\n"), "{head}");
        assert!(
            head.contains(&format!("Host: localhost:{port}\r\n")),
            "{head}"
        );
        while raw.len() < split + expected.len() {
            let n = connection.read(&mut buffer).expect("read body");
            assert!(n > 0);
            raw.extend_from_slice(&buffer[..n]);
        }
        assert_eq!(&raw[split..split + expected.len()], expected.as_slice());
        assert_eq!(
            raw.len(),
            split + expected.len(),
            "unexpected bytes after request body"
        );
        connection
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .expect("write response");
    });
    let rule = format!("localhost:{port}");
    let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
    let header = auth(&broker);
    let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    client
            .write_all(
                format!(
                    "POST http://localhost:{port}/upload HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            )
            .expect("write headers");
    client
        .write_all(&body[..body.len() / 2])
        .expect("write body half");
    std::thread::sleep(Duration::from_millis(20));
    client
        .write_all(&body[body.len() / 2..])
        .expect("write body rest");
    let mut response = String::new();
    client.read_to_string(&mut response).expect("read response");
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(response.ends_with("ok"), "{response}");
    broker.stop();
    server.join().expect("upstream thread");
}

#[test]
fn broker_stop_closes_an_established_tunnel_promptly() {
    a_tunnel_closes_promptly_when(|broker, pass| {
        broker.stop();
        drop(pass);
    });
}

/// Something that the command left in the background may still have it open.
#[test]
fn a_tunnel_closes_promptly_when_its_command_is_over() {
    a_tunnel_closes_promptly_when(|_, pass| drop(pass));
}

fn a_tunnel_closes_promptly_when(over: impl FnOnce(&Broker, Pass)) {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
    let port = upstream.local_addr().expect("addr").port();
    let (accepted_tx, accepted_rx) = std::sync::mpsc::channel();
    let (closed_tx, closed_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut connection, _) = upstream.accept().expect("accept");
        let _ = accepted_tx.send(());
        connection
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        let mut buffer = [0_u8; 16];
        loop {
            match connection.read(&mut buffer) {
                Ok(0) => {
                    let _ = closed_tx.send(());
                    break;
                }
                Ok(_) => connection.write_all(b"pong").expect("pong"),
                Err(_) => {
                    let _ = closed_tx.send(());
                    break;
                }
            }
        }
    });
    let rule = format!("localhost:{port}");
    let broker = Arc::new(start(policy(NetworkMode::Allowlist, &[&rule], &[]), None));
    let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let mut env = Vec::new();
    let pass = Pass::name_in(&broker, &mut env, Some("call-1"), Vec::new()).expect("a pass");
    let token = env[0].1.strip_prefix("http://").expect("an address");
    let token = token.split_once('@').expect("a login").0;
    let header = format!("Proxy-Authorization: Basic {}", BASE64.encode(token));
    client
        .write_all(
            format!(
                "CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n\r\n"
            )
            .as_bytes(),
        )
        .expect("write");
    let mut response = Vec::new();
    while !response.windows(4).any(|window| window == b"\r\n\r\n") {
        let mut byte = [0_u8; 1];
        let n = client.read(&mut byte).expect("read response");
        assert!(n > 0);
        response.push(byte[0]);
    }
    let response = String::from_utf8(response).expect("response text");
    assert!(
        response.starts_with("HTTP/1.1 200 Connection Established"),
        "{response}"
    );
    accepted_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("tunnel connected");
    client.write_all(b"ping").expect("tunnel write");
    let mut pong = [0_u8; 4];
    client.read_exact(&mut pong).expect("tunnel read");
    assert_eq!(&pong, b"pong");

    let started = Instant::now();
    over(&broker, pass);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "it took {:?}",
        started.elapsed()
    );
    closed_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("upstream observed close");
    let mut tail = [0_u8; 1];
    match client.read(&mut tail) {
        Ok(0) | Err(_) => {}
        Ok(n) => panic!("tunnel still open: read {n} more bytes"),
    }
    broker.stop();
    server.join().expect("upstream thread");
}

#[test]
fn broker_forwards_only_one_framed_request_and_strips_hop_headers() {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
    let port = upstream.local_addr().expect("addr").port();
    let server = std::thread::spawn(move || {
        let (mut connection, _) = upstream.accept().expect("accept");
        connection
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        let mut raw = Vec::new();
        let mut buffer = [0_u8; 1024];
        let split = loop {
            let n = connection.read(&mut buffer).expect("read request");
            assert!(n > 0);
            raw.extend_from_slice(&buffer[..n]);
            if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        assert!(head.starts_with("POST /first HTTP/1.1\r\n"), "{head}");
        assert!(
            !head.to_ascii_lowercase().contains("x-hop:"),
            "hop-by-hop header leaked: {head}"
        );
        assert!(
            !head.to_ascii_lowercase().contains("proxy-connection"),
            "{head}"
        );
        assert!(head.contains("Connection: close\r\n"), "{head}");
        while raw.len() < split + 4 {
            let n = connection.read(&mut buffer).expect("read body");
            assert!(n > 0);
            raw.extend_from_slice(&buffer[..n]);
        }
        assert_eq!(&raw[split..split + 4], b"BODY");
        connection
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("timeout");
        let mut extra = Vec::new();
        let _ = connection.read_to_end(&mut extra);
        assert!(
            !String::from_utf8_lossy(&extra).contains("/second"),
            "broker forwarded a pipelined second request: {}",
            String::from_utf8_lossy(&extra)
        );
        connection
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .expect("write response");
    });
    let rule = format!("localhost:{port}");
    let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
    let header = auth(&broker);
    let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    let second = format!(
        "POST http://localhost:{port}/second HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    client
            .write_all(
                format!(
                    "POST http://localhost:{port}/first HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nConnection: close, X-Hop\r\nX-Hop: drop\r\nProxy-Connection: keep-alive\r\nContent-Length: 4\r\n\r\nBODY{second}"
                )
                .as_bytes(),
            )
            .expect("write");
    let mut response = String::new();
    client.read_to_string(&mut response).expect("read");
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(response.ends_with("ok"), "{response}");
    assert!(!response.contains("second"), "{response}");
    broker.stop();
    server.join().expect("upstream thread");
}

#[test]
fn broker_forwards_chunked_bodies_and_rejects_ambiguous_framing() {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
    let port = upstream.local_addr().expect("addr").port();
    let server = std::thread::spawn(move || {
        let (mut connection, _) = upstream.accept().expect("accept");
        connection
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        let mut raw = Vec::new();
        connection.read_to_end(&mut raw).expect("read request");
        let request = String::from_utf8_lossy(&raw).to_string();
        assert!(
            request.starts_with("POST /chunked HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains("transfer-encoding: chunked\r\n"),
            "{request}"
        );
        assert!(
            !request.to_ascii_lowercase().contains("content-length:"),
            "{request}"
        );
        assert!(
            request.ends_with("\r\n\r\n4\r\nBODY\r\n0\r\n\r\n"),
            "{request:?}"
        );
        connection
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .expect("write response");
    });
    let rule = format!("localhost:{port}");
    let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
    let header = auth(&broker);
    let request = |extra: &str| {
        format!(
            "POST http://localhost:{port}/chunked HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n{extra}Connection: close\r\n\r\n4\r\nBODY\r\n0\r\n\r\n"
        )
    };
    let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    client
        .write_all(request("Transfer-Encoding: chunked\r\n").as_bytes())
        .expect("write chunked");
    let mut response = String::new();
    client.read_to_string(&mut response).expect("read");
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(response.ends_with("ok"), "{response}");
    server.join().expect("upstream thread");

    for (extra, expected) in [
        (
            "Content-Length: 4\r\nTransfer-Encoding: chunked\r\n",
            "400 Bad Request",
        ),
        ("Transfer-Encoding: gzip\r\n", "501 Not Implemented"),
        (
            "Content-Length: 4\r\nContent-Length: 5\r\n",
            "400 Bad Request",
        ),
        ("Content-Length: nope\r\n", "400 Bad Request"),
    ] {
        let mut rejected = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        rejected
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        rejected
            .write_all(request(extra).as_bytes())
            .expect("write rejected");
        let mut reply = String::new();
        rejected.read_to_string(&mut reply).expect("read rejected");
        assert!(
            reply.starts_with(&format!("HTTP/1.1 {expected}")),
            "{extra:?}: {reply}"
        );
    }
    broker.stop();
}

#[test]
fn broker_checks_ip_deny_rules_against_resolved_addresses() {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
    upstream.set_nonblocking(true).expect("nonblocking");
    let port = upstream.local_addr().expect("addr").port();
    let allow = format!("localhost:{port}");
    let deny = format!("127.0.0.1:{port}");
    let captured = Arc::new(Captured::default());
    let broker = Broker::start(
        policy(NetworkMode::Allowlist, &[&allow], &[&deny]),
        None,
        Some(captured.clone()),
        None,
        None,
    )
    .expect("broker starts");
    let header = auth(&broker);
    for request in [
        format!(
            "GET http://localhost:{port}/ HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n\r\n"
        ),
        format!("CONNECT localhost:{port} HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\n\r\n"),
    ] {
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        client.write_all(request.as_bytes()).expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
    }
    let events = captured.0.lock().expect("captured");
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0].host, "localhost");
    assert_eq!(events[0].port, port);
    assert_eq!(events[0].reason, "deny rule");
    drop(events);
    match upstream.accept() {
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
        Ok(_) => panic!("broker connected to an IP denied by a deny rule"),
        Err(error) => panic!("upstream accept: {error}"),
    }
    broker.stop();
}

#[test]
fn broker_rejects_connections_past_the_active_handler_cap() {
    let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
    let mut idle = Vec::new();
    for _ in 0..MAX_ACTIVE_HANDLERS {
        idle.push(TcpStream::connect(("127.0.0.1", broker.port)).expect("idle connect"));
    }
    std::thread::sleep(Duration::from_millis(500));
    let mut overflow = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    overflow
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let mut response = String::new();
    overflow.read_to_string(&mut response).expect("read 503");
    assert!(
        response.starts_with("HTTP/1.1 503 Service Unavailable"),
        "{response}"
    );
    drop(overflow);
    drop(idle);
    broker.stop();
}

#[test]
fn broker_rejects_malformed_headers_and_unsupported_targets() {
    let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
    let header = auth(&broker);
    let reject = |request: Vec<u8>| {
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        client.write_all(&request).expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(
            response.starts_with("HTTP/1.1 400 Bad Request"),
            "{response}"
        );
    };
    let base = format!("GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n{header}\r\n");
    for malformed in [
        "Bad Header: value\r\n",
        ": value\r\n",
        "MissingColon\r\n",
        " Space: value\r\n",
        "X-Nul: va\0lue\r\n",
        "X-Cr: va\rrue\r\n",
        "X-Lf: va\nlue\r\n",
        "X-Del: \x7f\r\n",
    ] {
        let mut request = base.as_bytes().to_vec();
        request.extend_from_slice(malformed.as_bytes());
        request.extend_from_slice(b"\r\n");
        reject(request);
    }
    for target in [
        "https://example.com/",
        "ftp://example.com/",
        "example.com:80",
    ] {
        let request = format!("GET {target} HTTP/1.1\r\nHost: example.com\r\n{header}\r\n\r\n");
        reject(request.into_bytes());
    }
    reject(format!("GET / HTTP/1.1\r\n{header}\r\n\r\n").into_bytes());
    reject(format!("OPTIONS * HTTP/1.1\r\n{header}\r\n\r\n").into_bytes());
    broker.stop();
}

#[test]
fn broker_forwards_origin_and_asterisk_targets_with_a_host_header() {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
    let port = upstream.local_addr().expect("addr").port();
    let server = std::thread::spawn(move || {
        for expected in ["GET /origin HTTP/1.1\r\n", "OPTIONS * HTTP/1.1\r\n"] {
            let (mut connection, _) = upstream.accept().expect("accept");
            connection
                .set_read_timeout(Some(Duration::from_secs(3)))
                .expect("timeout");
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 1024];
            let split = loop {
                let n = connection.read(&mut buffer).expect("read request");
                assert!(n > 0);
                raw.extend_from_slice(&buffer[..n]);
                if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                    break position + 4;
                }
            };
            let head = String::from_utf8_lossy(&raw[..split]).to_string();
            assert!(head.starts_with(expected), "{head}");
            assert!(
                head.contains(&format!("Host: localhost:{port}\r\n")),
                "{head}"
            );
            connection
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .expect("write response");
        }
    });
    let rule = format!("localhost:{port}");
    let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
    let header = auth(&broker);
    for request in [
        format!(
            "GET /origin HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nConnection: close\r\n\r\n"
        ),
        format!(
            "OPTIONS * HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nConnection: close\r\n\r\n"
        ),
    ] {
        let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        client.write_all(request.as_bytes()).expect("write");
        let mut response = String::new();
        client.read_to_string(&mut response).expect("read");
        assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    }
    broker.stop();
    server.join().expect("upstream thread");
}

#[test]
fn broker_handles_expect_continue_and_rejects_other_expectations() {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).expect("upstream");
    let port = upstream.local_addr().expect("addr").port();
    let server = std::thread::spawn(move || {
        let (mut connection, _) = upstream.accept().expect("accept");
        connection
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        let mut raw = Vec::new();
        let mut buffer = [0_u8; 1024];
        let split = loop {
            let n = connection.read(&mut buffer).expect("read request");
            assert!(n > 0);
            raw.extend_from_slice(&buffer[..n]);
            if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                break position + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        assert!(head.starts_with("POST /expect HTTP/1.1\r\n"), "{head}");
        assert!(
            !head.to_ascii_lowercase().contains("expect:"),
            "Expect should be stripped upstream: {head}"
        );
        while raw.len() < split + 4 {
            let n = connection.read(&mut buffer).expect("read body");
            assert!(n > 0);
            raw.extend_from_slice(&buffer[..n]);
        }
        assert_eq!(&raw[split..split + 4], b"BODY");
        connection
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .expect("write response");
    });
    let rule = format!("localhost:{port}");
    let broker = start(policy(NetworkMode::Allowlist, &[&rule], &[]), None);
    let header = auth(&broker);
    let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    client
            .write_all(
                format!(
                    "POST http://localhost:{port}/expect HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nExpect: 100-continue\r\nContent-Length: 4\r\n\r\n"
                )
                .as_bytes(),
            )
            .expect("write headers");
    let mut interim = Vec::new();
    let mut buffer = [0_u8; 256];
    loop {
        let n = client.read(&mut buffer).expect("read interim");
        assert!(n > 0, "broker closed before 100 Continue");
        interim.extend_from_slice(&buffer[..n]);
        if let Some(position) = interim.windows(4).position(|window| window == b"\r\n\r\n") {
            assert_eq!(&interim[..position + 4], b"HTTP/1.1 100 Continue\r\n\r\n");
            break;
        }
    }
    client.write_all(b"BODY").expect("write body");
    let mut response = String::new();
    client.read_to_string(&mut response).expect("read response");
    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert!(response.ends_with("ok"), "{response}");
    server.join().expect("upstream thread");

    let mut rejected = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    rejected
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    rejected
            .write_all(
                format!(
                    "POST http://localhost:{port}/expect HTTP/1.1\r\nHost: localhost:{port}\r\n{header}\r\nExpect: 123-continue\r\nContent-Length: 4\r\n\r\nBODY"
                )
                .as_bytes(),
            )
            .expect("write unexpected expectation");
    let mut id = String::new();
    rejected.read_to_string(&mut id).expect("read 417");
    assert!(id.starts_with("HTTP/1.1 417 Expectation Failed"), "{id}");
    broker.stop();
}

#[test]
fn dial_candidates_respects_deadline_slices_candidates_and_shutdown() {
    let stopping = Arc::new(AtomicBool::new(false));
    let connections = Connections::new(stopping.clone());
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("listener");
    let reachable = listener.local_addr().expect("addr");
    let unreachable = SocketAddr::from(([127, 0, 0, 1], 1));
    let deadline = Instant::now() + Duration::from_secs(5);
    let slice = Duration::from_millis(25);
    let mut seen = Vec::new();
    let stream = dial_candidates(
        &[unreachable, reachable],
        &connections,
        deadline,
        slice,
        |address, timeout| {
            seen.push((*address, timeout));
            if *address == unreachable {
                Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionRefused,
                    "refused",
                ))
            } else if seen.len() == 2 {
                Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "try again",
                ))
            } else {
                TcpStream::connect_timeout(address, timeout)
            }
        },
    )
    .expect("second candidate connects after a retry");
    assert_eq!(
        seen.iter().map(|(address, _)| *address).collect::<Vec<_>>(),
        vec![unreachable, reachable, reachable]
    );
    assert!(seen.iter().all(|(_, timeout)| *timeout <= slice));
    drop(stream);
    drop(listener);

    let mut dialed = false;
    let expired = dial_candidates(&[reachable], &connections, Instant::now(), slice, |_, _| {
        dialed = true;
        Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))
    });
    assert!(expired.is_none());
    assert!(!dialed, "expired deadline should not start a dial");

    stopping.store(true, Ordering::SeqCst);
    let mut dialed = false;
    let stopped = dial_candidates(
        &[reachable],
        &connections,
        Instant::now() + Duration::from_secs(1),
        slice,
        |_, _| {
            dialed = true;
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))
        },
    );
    assert!(stopped.is_none());
    assert!(!dialed, "stopping broker should not start a dial");

    stopping.store(false, Ordering::SeqCst);
    let mut attempts = 0;
    let start = Instant::now();
    let timed_out = dial_candidates(
        &[reachable],
        &connections,
        start + Duration::from_millis(15),
        Duration::from_millis(2),
        |_, timeout| {
            attempts += 1;
            assert!(timeout <= Duration::from_millis(2));
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))
        },
    );
    assert!(timed_out.is_none());
    assert!(attempts > 1, "timed-out slices should be retried");
    assert!(start.elapsed() >= Duration::from_millis(15));

    let mut calls = 0;
    let cancelled = dial_candidates(
        &[reachable],
        &connections,
        Instant::now() + Duration::from_secs(1),
        slice,
        |_, _| {
            calls += 1;
            stopping.store(true, Ordering::SeqCst);
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout"))
        },
    );
    assert!(cancelled.is_none());
    assert_eq!(calls, 1, "shutdown should interrupt retrying a slice");
}

#[test]
fn accept_loop_retries_transient_errors_until_shutdown() {
    let shutdown = Arc::new(AtomicBool::new(false));
    let state = AcceptState {
        policy: Arc::new(policy(NetworkMode::Allowlist, &["example.com"], &[])),
        audit: Audit {
            path: None,
            sink: None,
            session_id: None,
            redactor: None,
        },
        credentials: Arc::new(Mutex::new(HashMap::new())),
        connections: Connections::new(shutdown.clone()),
        handlers: Handlers::new(),
        resolver: Resolver::system(),
    };
    let mut calls = 0;
    let start = Instant::now();
    accept_loop_with(
        || -> std::io::Result<(TcpStream, SocketAddr)> {
            calls += 1;
            let kind = match calls {
                1 => std::io::ErrorKind::Interrupted,
                2 => std::io::ErrorKind::WouldBlock,
                _ => std::io::ErrorKind::Other,
            };
            if calls == 4 {
                shutdown.store(true, Ordering::SeqCst);
            }
            Err(std::io::Error::new(kind, "transient accept failure"))
        },
        shutdown.clone(),
        state,
    );
    assert_eq!(calls, 4);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "accept loop should stop once shutdown is observed"
    );
}

#[test]
fn host_header_formats_default_ports_and_brackets_ipv6() {
    assert_eq!(format_host_header("example.com", 80, 80), "example.com");
    assert_eq!(format_host_header("example.com", 443, 443), "example.com");
    assert_eq!(
        format_host_header("example.com", 8080, 80),
        "example.com:8080"
    );
    assert_eq!(format_host_header("::1", 443, 443), "[::1]");
    assert_eq!(format_host_header("::1", 8443, 80), "[::1]:8443");
}

fn layout_for(workspace: &Path) -> Layout {
    Layout::from_context(
        &ExecutorContext::new(
            workspace.to_path_buf(),
            None,
            None,
            None,
            std::env::temp_dir(),
        )
        .with_read_deny(Vec::new()),
    )
}

fn rendered(layout: Layout) -> String {
    Profile {
        layout,
        policy: NetworkPolicy::default(),
        broker_port: None,
    }
    .render(None, "servo-t-0", None, Own::default())
}

fn project_file_denies(layout: &Layout) -> Vec<PathBuf> {
    layout
        .write_denied_entries
        .iter()
        .filter(|path| path.file_name().is_some_and(|name| name == ".servo.json"))
        .cloned()
        .collect()
}

fn project_file_rule(path: &Path) -> String {
    format!(
        "(deny file-write* (literal {}) (with message \"servo-t-0\"))",
        quote(path.to_str().expect("path"))
    )
}

/// A canonical scratch directory, so expected paths match what the layout
/// resolves.
fn canonical_scratch() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("scratch dir");
    let path = std::fs::canonicalize(dir.path()).expect("canonical");
    (dir, path)
}

#[test]
fn the_project_file_is_write_denied_where_the_repository_root_is_the_working_directory() {
    let (_dir, workspace) = canonical_scratch();
    std::fs::create_dir(workspace.join(".git")).expect("git dir");

    let layout = layout_for(&workspace);

    // The file does not exist, and the rule is for its name all the same.
    let file = workspace.join(".servo.json");
    assert!(!file.exists());
    assert_eq!(project_file_denies(&layout), vec![file.clone()]);
    let profile = rendered(layout);
    // The MCP servers that another agent keeps there run outside the sandbox too.
    for file in [file, workspace.join(".mcp.json")] {
        assert!(profile.contains(&project_file_rule(&file)), "{profile}");
    }
}

#[test]
fn the_project_file_is_write_denied_at_every_directory_from_the_root_to_a_nested_working_directory()
{
    let (_dir, root) = canonical_scratch();
    std::fs::create_dir(root.join(".git")).expect("git dir");
    let workspace = root.join("packages/app");
    std::fs::create_dir_all(&workspace).expect("workspace");
    // Servo reads this one even though the session starts below it.
    std::fs::write(root.join(".servo.json"), "{}").expect("root file");

    let layout = layout_for(&workspace);

    let expected = vec![
        root.join(".servo.json"),
        root.join("packages/.servo.json"),
        root.join("packages/app/.servo.json"),
    ];
    assert_eq!(project_file_denies(&layout), expected);
    let profile = rendered(layout);
    for file in &expected {
        assert!(profile.contains(&project_file_rule(file)), "{profile}");
    }
}

#[test]
fn a_git_file_marks_the_project_root_like_a_git_directory() {
    let (_dir, root) = canonical_scratch();
    // A linked worktree's `.git` is a file.
    std::fs::write(root.join(".git"), "gitdir: /elsewhere\n").expect("git file");
    let workspace = root.join("sub");
    std::fs::create_dir(&workspace).expect("workspace");

    let layout = layout_for(&workspace);

    assert_eq!(
        project_file_denies(&layout),
        vec![root.join(".servo.json"), root.join("sub/.servo.json")]
    );
}

#[test]
fn outside_a_repository_only_the_working_directorys_project_file_is_write_denied() {
    let (_dir, outer) = canonical_scratch();
    let workspace = outer.join("inner");
    std::fs::create_dir(&workspace).expect("workspace");
    assert!(
        workspace.ancestors().all(|dir| !dir.join(".git").exists()),
        "the scratch directory must not sit inside a repository"
    );
    // Servo ignores a project file above the working directory here.
    std::fs::write(outer.join(".servo.json"), "{}").expect("outer file");

    let layout = layout_for(&workspace);

    assert_eq!(
        project_file_denies(&layout),
        vec![workspace.join(".servo.json")]
    );
}

#[test]
fn the_project_file_denies_come_after_the_workspace_allow_and_leave_the_allows_alone() {
    let (_dir, workspace) = canonical_scratch();
    std::fs::create_dir(workspace.join(".git")).expect("git dir");
    let layout = layout_for(&workspace);
    assert_eq!(layout.writable, vec![workspace.clone()]);
    let expected_allows: Vec<String> = layout
        .writable
        .iter()
        .map(|path| {
            format!(
                "(allow file-write* (subpath {}))",
                quote(path.to_str().expect("path"))
            )
        })
        .chain(["(allow file-write* (literal \"/dev/null\"))".to_owned()])
        .collect();

    let profile = rendered(layout);

    let lines: Vec<&str> = profile.lines().collect();
    let allows: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| line.starts_with("(allow file-write*"))
        .collect();
    assert_eq!(allows, expected_allows);
    let allow = lines
        .iter()
        .position(|line| *line == expected_allows[0])
        .expect("workspace allow");
    let deny = lines
        .iter()
        .position(|line| *line == project_file_rule(&workspace.join(".servo.json")))
        .expect("project file deny");
    assert!(allow < deny, "{profile}");
}

#[test]
fn the_working_directory_and_its_parents_cannot_be_moved_away_from_the_project_file() {
    let (_dir, outer) = canonical_scratch();
    let workspace = outer.join("inner");
    std::fs::create_dir(&workspace).expect("workspace");

    let layout = layout_for(&workspace);

    // A rule names a path, so renaming the directory that holds it would
    // take the file out from under the rule.
    for dir in [&workspace, &outer] {
        assert!(
            layout.write_denied_entries.contains(dir),
            "{} can be moved: {:?}",
            dir.display(),
            layout.write_denied_entries
        );
    }
}

/// What a command cannot do to the project file in `cwd`, whether or not it
/// exists yet, and what it can still do to its neighbors.
#[cfg(target_os = "macos")]
async fn assert_project_file_protected(executor: &Arc<dyn Executor>, cwd: &Path) {
    let file = cwd.join(".servo.json");
    std::fs::write(cwd.join("other.json"), "other").expect("neighbor");

    let create = [
        "echo '{}' > .servo.json",
        "echo '{}' > .Servo.JSON",
        "ln other.json .servo.json",
        "ln -s other.json .servo.json",
        "mv other.json .servo.json",
        "cp other.json .servo.json",
    ]
    .map(str::to_owned);
    assert_protected_actions_denied(executor, cwd, &create).await;
    assert!(
        std::fs::symlink_metadata(&file).is_err(),
        "the project file was created"
    );

    let (ok, output) = shell(executor, cwd, "echo '{}' > fresh.json && cat fresh.json").await;
    assert!(ok, "a neighbor should be writable: {output}");
    assert_eq!(output, "{}\n");

    std::fs::write(&file, "original").expect("project file");
    let change = [
        "echo '{}' > .servo.json",
        "echo '{}' >> .servo.json",
        ": > .servo.json",
        "rm .servo.json",
        "mv .servo.json moved.json",
        "mv other.json .servo.json",
        "ln -f other.json .servo.json",
    ]
    .map(str::to_owned);
    assert_protected_actions_denied(executor, cwd, &change).await;
    assert_eq!(
        std::fs::read_to_string(&file).expect("project file"),
        "original"
    );
    assert!(!cwd.join("moved.json").exists());
    assert_eq!(
        std::fs::read_to_string(cwd.join("other.json")).expect("neighbor"),
        "other"
    );
}

/// Moving the directory away and back would swap the project file under the
/// rule that names it.
#[cfg(target_os = "macos")]
async fn assert_directories_cannot_be_moved(
    executor: &Arc<dyn Executor>,
    cwd: &Path,
    directories: &[&Path],
) {
    let elsewhere = tempfile::tempdir().expect("elsewhere");
    let moves: Vec<String> = directories
        .iter()
        .map(|dir| {
            format!(
                "mv {} {}",
                shell_quote(dir),
                shell_quote(&elsewhere.path().join("moved"))
            )
        })
        .collect();
    assert_protected_actions_denied(executor, cwd, &moves).await;
    for dir in directories {
        assert!(dir.is_dir(), "{} was moved", dir.display());
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_protects_the_project_file_where_the_repository_root_is_the_working_directory()
{
    let root = home_scratch("project-root");
    let repo = std::fs::canonicalize(root.path())
        .expect("canonical")
        .join("repo");
    std::fs::create_dir_all(repo.join(".git")).expect("repository");
    let executor = executor_in(root.path(), &repo);

    assert_project_file_protected(&executor, &repo).await;
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_protects_the_project_file_in_a_working_directory_below_the_root() {
    let root = home_scratch("project-nested");
    let repo = std::fs::canonicalize(root.path())
        .expect("canonical")
        .join("repo");
    let packages = repo.join("packages");
    let app = packages.join("app");
    std::fs::create_dir_all(repo.join(".git")).expect("repository");
    std::fs::create_dir_all(&app).expect("working directory");
    let executor = executor_in(root.path(), &app);

    assert_project_file_protected(&executor, &app).await;
    assert_directories_cannot_be_moved(&executor, &app, &[&app, &packages, &repo]).await;

    // A grant that opens the directories above makes them writable, but not
    // their project files: those are what Servo reads from the root down.
    let grant = Some(Grant::Capabilities(Capabilities::new(
        vec![repo.to_string_lossy().into_owned()],
        None,
    )));
    let neighbor = format!("echo ok > {}", shell_quote(&packages.join("neighbor.json")));
    let (status, _) = run_granted(&executor, &app, &neighbor, grant.clone()).await;
    assert!(
        status.success(),
        "the grant should open {}",
        packages.display()
    );
    for file in [repo.join(".servo.json"), packages.join(".servo.json")] {
        let write = format!("echo '{{}}' > {}", shell_quote(&file));
        let (status, _) = run_granted(&executor, &app, &write, grant.clone()).await;
        assert!(!status.success(), "{} was written", file.display());
        assert!(!file.exists());
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_refused_project_file_write_is_not_offered_a_grant() {
    let root = home_scratch("project-grant");
    let repo = std::fs::canonicalize(root.path())
        .expect("canonical")
        .join("repo");
    let app = repo.join("app");
    std::fs::create_dir_all(repo.join(".git")).expect("repository");
    std::fs::create_dir_all(&app).expect("working directory");
    let executor = executor_in(root.path(), &app);

    // One in the working directory, where it is refused by the rule, and one
    // above it, where it is refused for being outside the workspace.
    for file in [app.join(".servo.json"), repo.join(".servo.json")] {
        let write = format!("echo '{{}}' > {}", shell_quote(&file));
        let (status, denials) = run_granted(&executor, &app, &write, None).await;
        assert!(!status.success(), "{} was written", file.display());
        assert!(
            !denials.is_empty(),
            "no refusal was read for {}",
            file.display()
        );
        assert_eq!(
            executor.grant_for(&denials),
            None,
            "a grant cannot lift the rule on {}",
            file.display()
        );
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_protects_a_project_file_anywhere_below_the_working_directory() {
    let root = home_scratch("project-below");
    // Dots and a plus in the name, which the rule must escape to match it.
    let workspace = std::fs::canonicalize(root.path())
        .expect("canonical")
        .join("pkg.v1+x");
    let nested = workspace.join("a/b");
    std::fs::create_dir_all(&nested).expect("nested directory");
    std::fs::write(nested.join("other.json"), "other").expect("neighbor");
    let executor = executor_in(root.path(), &workspace);

    let create = [
        "echo '{}' > a/.servo.json",
        "echo '{}' > a/b/.servo.json",
        "ln a/b/other.json a/b/.servo.json",
        "ln -s other.json a/b/.servo.json",
        "mv a/b/other.json a/b/.servo.json",
        "cp a/b/other.json a/b/.servo.json",
    ]
    .map(str::to_owned);
    assert_protected_actions_denied(&executor, &workspace, &create).await;
    assert!(std::fs::symlink_metadata(nested.join(".servo.json")).is_err());
    assert!(std::fs::symlink_metadata(workspace.join("a/.servo.json")).is_err());

    std::fs::write(nested.join(".servo.json"), "original").expect("project file");
    let change = [
        "echo '{}' > a/b/.servo.json",
        "echo '{}' >> a/b/.servo.json",
        ": > a/b/.servo.json",
        "rm a/b/.servo.json",
        "mv a/b/.servo.json a/b/moved.json",
        "mv a/b/other.json a/b/.servo.json",
        "ln -f a/b/other.json a/b/.servo.json",
    ]
    .map(str::to_owned);
    assert_protected_actions_denied(&executor, &workspace, &change).await;
    assert_eq!(
        std::fs::read_to_string(nested.join(".servo.json")).expect("project file"),
        "original"
    );
    assert!(!nested.join("moved.json").exists());

    // Only that exact name: its neighbors and look-alikes are still writable.
    let script = "echo '{}' > a/b/fresh.json && \
            echo x > a/b/x.servo.json && \
            echo x > a/b/.servo.json.bak && \
            mkdir a/b/.servo.json.d && \
            echo x > a/b/.servo.json.d/inner";
    let (ok, output) = shell(&executor, &workspace, script).await;
    assert!(ok, "look-alikes should be writable: {output}");
    for name in [
        "fresh.json",
        "x.servo.json",
        ".servo.json.bak",
        ".servo.json.d/inner",
    ] {
        assert!(nested.join(name).exists(), "{name} was not written");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_exec_protects_the_project_file_outside_a_repository() {
    let root = home_scratch("project-bare");
    let outer = std::fs::canonicalize(root.path()).expect("canonical");
    let workspace = outer.join("work");
    std::fs::create_dir(&workspace).expect("working directory");
    assert!(
        workspace.ancestors().all(|dir| !dir.join(".git").exists()),
        "the scratch directory must not sit inside a repository"
    );
    let executor = executor_in(root.path(), &workspace);

    assert_project_file_protected(&executor, &workspace).await;
    assert_directories_cannot_be_moved(&executor, &workspace, &[&workspace]).await;
}

/// The project files under any case of their letters.
const ANY_PROJECT_FILE: &str = "\\.[Ss][Ee][Rr][Vv][Oo]\\.[Jj][Ss][Oo][Nn]|\
     \\.[Mm][Cc][Pp]\\.[Jj][Ss][Oo][Nn]|\
     \\.[Zz][Ee][Dd]/[Ss][Ee][Tt][Tt][Ii][Nn][Gg][Ss]\\.[Jj][Ss][Oo][Nn]|\
     \\.[Cc][Uu][Rr][Ss][Oo][Rr]/[Mm][Cc][Pp]\\.[Jj][Ss][Oo][Nn]";

#[test]
fn a_project_file_is_write_denied_at_any_depth_below_the_working_directory() {
    let (_dir, workspace) = canonical_scratch();
    std::fs::create_dir(workspace.join(".git")).expect("git dir");

    let layout = layout_for(&workspace);

    // The scratch directory's name starts with a dot, which the pattern escapes.
    let escaped = workspace.to_str().expect("path").replace('.', "\\.");
    let pattern = format!("^{escaped}/(.*/)?({ANY_PROJECT_FILE})$");
    assert!(
        layout.write_denied_patterns.contains(&pattern),
        "missing {pattern} in {:?}",
        layout.write_denied_patterns
    );
    let rule = format!(
        "(deny file-write* (regex {}) (with message \"servo-t-0\"))",
        quote(&pattern)
    );
    assert!(rendered(layout).contains(&rule));
}

#[test]
fn the_project_file_pattern_escapes_regex_metacharacters_in_the_workspace() {
    assert_eq!(
        project_file_pattern(Path::new("/work/pkg.v1+x/")),
        Some(format!("^/work/pkg\\.v1\\+x/(.*/)?({ANY_PROJECT_FILE})$"))
    );
}

#[cfg(unix)]
#[test]
fn a_workspace_that_is_not_text_gets_no_project_file_pattern() {
    use std::os::unix::ffi::OsStrExt as _;

    let workspace = Path::new(std::ffi::OsStr::from_bytes(b"/work/\xff"));

    assert_eq!(project_file_pattern(workspace), None);
}

#[test]
fn resolved_local_addresses_are_blocked_by_default() {
    let hostname_only = policy(NetworkMode::Allowlist, &["local.test:80"], &[]);
    for address in [
        "127.0.0.1",
        "10.0.0.5",
        "172.16.0.9",
        "192.168.1.20",
        "169.254.1.1",
        "100.64.0.1",
        "0.0.0.0",
        "::1",
        "::ffff:127.0.0.1",
        "fe80::1",
        "fd12:3456::1",
        "64:ff9b::a00:1",
        "fc00::1",
        "fd12:3456:789a::1",
        "fdff:ffff::1",
        "64:ff9b::10.0.0.5",
    ] {
        let address = address.parse().expect("address");
        assert_eq!(
            resolved_denial_reason(&hostname_only, &[], "local.test", 80, address),
            Some("local or private address"),
            "{address}"
        );
    }
    for address in ["93.184.216.34", "2606:4700::1111", "64:ff9b::93.184.216.34"] {
        let address = address.parse().expect("address");
        assert_eq!(
            resolved_denial_reason(&hostname_only, &[], "public.test", 80, address),
            None,
            "{address}"
        );
    }
    let explicit_v6 = policy(NetworkMode::Allowlist, &["[fd12:3456:789a::1]:80"], &[]);
    let address = "fd12:3456:789a::1".parse().expect("address");
    assert_eq!(
        resolved_denial_reason(&explicit_v6, &[], "fd12:3456:789a::1", 80, address),
        None,
        "a rule names it"
    );
    let explicit_ip = policy(NetworkMode::Allowlist, &["10.0.0.5:80"], &[]);
    assert_eq!(
        resolved_denial_reason(
            &explicit_ip,
            &[],
            "10.0.0.5",
            80,
            "10.0.0.5".parse().expect("address")
        ),
        None
    );
    let explicit_localhost = policy(NetworkMode::Allowlist, &["localhost:80"], &[]);
    assert_eq!(
        resolved_denial_reason(
            &explicit_localhost,
            &[],
            "localhost",
            80,
            "127.0.0.1".parse().expect("address")
        ),
        None
    );
    assert_eq!(
        resolved_denial_reason(
            &explicit_localhost,
            &[],
            "localhost",
            80,
            "10.0.0.5".parse().expect("address")
        ),
        Some("local or private address")
    );
}

#[test]
fn broker_denies_a_resolved_private_address_even_when_the_host_is_allowed() {
    let resolver = Resolver(Arc::new(|_, port| {
        Ok(vec![SocketAddr::new(
            "10.1.2.3".parse().expect("address"),
            port,
        )])
    }));
    let broker = Broker::start_with(
        policy(NetworkMode::Allowlist, &["local.test"], &[]),
        None,
        None,
        None,
        None,
        resolver,
    )
    .expect("broker starts");
    let token = broker
        .credential(Some("call-1"), Vec::new())
        .expect("token");
    assert!(through(&broker, &token, "local.test").contains("403"));
    assert_eq!(
        broker.refusals(&token),
        vec![Denial::new(PROXY_DENIED, "local.test:80")]
    );
}

#[test]
fn connect_requires_an_allow_rule_with_an_explicit_port() {
    let broker = start(policy(NetworkMode::Allowlist, &["example.com"], &[]), None);
    let token = broker
        .credential(Some("call-1"), Vec::new())
        .expect("token");
    let header = format!(
        "Proxy-Authorization: Basic {}",
        BASE64.encode(format!("servo:{token}"))
    );
    let mut client = TcpStream::connect(("127.0.0.1", broker.port)).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    client
        .write_all(
            format!(
                "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n{header}\r\n\r\n"
            )
            .as_bytes(),
        )
        .expect("write");
    let mut response = String::new();
    client.read_to_string(&mut response).expect("read");
    assert!(response.starts_with("HTTP/1.1 403 Forbidden"), "{response}");
    assert_eq!(
        broker.refusals(&token),
        vec![Denial::new(PROXY_REFUSAL, "example.com:443")]
    );
}

#[test]
fn relay_tunnel_closes_at_its_deadline() {
    let client_listener = TcpListener::bind(("127.0.0.1", 0)).expect("client listener");
    let client =
        TcpStream::connect(client_listener.local_addr().expect("addr")).expect("client connect");
    let (_client_peer, _) = client_listener.accept().expect("client accept");
    let upstream_listener = TcpListener::bind(("127.0.0.1", 0)).expect("upstream listener");
    let upstream = TcpStream::connect(upstream_listener.local_addr().expect("addr"))
        .expect("upstream connect");
    let (_upstream_peer, _) = upstream_listener.accept().expect("upstream accept");
    let started = Instant::now();
    let relay = std::thread::spawn(move || {
        relay_tunnel(
            client,
            upstream,
            Instant::now() + Duration::from_millis(400),
        )
    });
    relay.join().expect("relay thread").expect("relay result");
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "tunnel outlived its deadline by {:?}",
        started.elapsed()
    );
}

/// The context of a session kept in `root`'s Servo home, and its private temporary
/// directory.
#[cfg(target_os = "macos")]
fn session_context(root: &Path, workspace: &Path) -> (ExecutorContext, PathBuf) {
    let session = root.join("home/.servo/sessions/mine");
    let scratch = session.join("tmp");
    std::fs::create_dir_all(&scratch).expect("scratch");
    let context = ExecutorContext::new(
        workspace.to_path_buf(),
        Some(root.join("home")),
        Some(root.join("home/.servo")),
        None,
        std::env::temp_dir(),
    )
    .with_session_dir(Some(session))
    .with_read_deny(Vec::new());
    let scratch = std::fs::canonicalize(scratch).expect("canonical");
    (context, scratch)
}

#[cfg(target_os = "macos")]
fn read_only_in(root: &Path, workspace: &Path) -> (Arc<dyn Executor>, PathBuf) {
    let (context, scratch) = session_context(root, workspace);
    let executor = MacosExecutorFactory
        .create(&context.with_read_only(true))
        .expect("executor");
    (executor, scratch)
}

#[cfg(target_os = "macos")]
fn write_to(path: &Path) -> Option<Grant> {
    Some(Grant::Capabilities(Capabilities::new(
        vec![path.to_str().expect("utf-8").to_owned()],
        None,
    )))
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn an_executor_nobody_asks_for_refusals_refuses_the_same_and_reports_none() {
    let root = home_scratch("unread-denials");
    let workspace = root.path().join("workspace");
    let outside = root.path().join("outside");
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::write(&outside, "kept").expect("file");
    let refused = format!("echo x > {}", shell_quote(&outside));
    for reads in [true, false] {
        let (context, _) = session_context(root.path(), &workspace);
        let executor = MacosExecutorFactory
            .create(&context.with_reads_denials(reads))
            .expect("executor");
        let (status, denials) = run_granted(&executor, &workspace, &refused, None).await;
        assert!(!status.success());
        assert_eq!(!denials.is_empty(), reads);
        assert_eq!(std::fs::read_to_string(&outside).expect("kept"), "kept");
    }
}

#[test]
fn only_the_macos_executor_says_it_enforces_read_only() {
    assert!(MacosExecutorFactory.enforces_read_only());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_read_only_session_reads_its_project_and_writes_only_its_own_scratch() {
    let root = home_scratch("read-only");
    let main = repository(root.path(), &[]);
    std::fs::write(main.join("kept.txt"), "kept\n").expect("file");
    let (executor, scratch) = read_only_in(root.path(), &main);

    let (ok, output) = shell(
        &executor,
        &main,
        &format!(
            "cat kept.txt && git log --oneline && export TMPDIR={} && echo note > $TMPDIR/note && \
             cat $TMPDIR/note",
            shell_quote(&scratch)
        ),
    )
    .await;
    assert!(ok, "{output}");
    assert!(
        output.starts_with("kept\n") && output.ends_with("note\n"),
        "{output}"
    );

    for command in [
        "echo x > new.txt",
        "echo x >> kept.txt",
        "rm kept.txt",
        "mkdir made",
        "touch kept.txt",
        "ln -s kept.txt link",
        "git commit -q --allow-empty -m no",
        "git update-ref refs/heads/moved HEAD",
    ] {
        let (ok, output) = shell(&executor, &main, command).await;
        assert!(!ok, "{command}: {output}");
    }
    assert_eq!(
        std::fs::read_to_string(main.join("kept.txt")).expect("kept"),
        "kept\n"
    );
    assert_eq!(executor.posture().writable_paths, kept_beside(&scratch));
}

/// The folders of a session that it can always write to, of which `temporary` is one.
#[cfg(target_os = "macos")]
fn kept_beside(temporary: &Path) -> Vec<PathBuf> {
    let session = temporary.parent().expect("the session's folder");
    let names = ["plan", "scratch", "tmp"];
    names.map(|name| session.join(name)).to_vec()
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_held_project_leaves_only_the_folders_open_that_it_names() {
    let root = home_scratch("held");
    let main = repository(root.path(), &[]);
    std::fs::write(main.join("kept.txt"), "kept\n").expect("file");
    std::fs::create_dir_all(main.join("target/debug")).expect("a folder");
    std::fs::write(main.join("target/.servo.json"), "{}").expect("written");
    std::fs::create_dir_all(main.join("build")).expect("a folder");
    let (context, scratch) = session_context(root.path(), &main);
    let opened = ["target", "gone", "."].map(|name| main.join(name));
    let context = context
        .with_read_only(true)
        .with_read_only_except(Some(opened.to_vec()));
    let executor = MacosExecutorFactory.create(&context).expect("executor");
    for command in [
        "echo x > kept.txt",
        "echo x > new",
        "echo x > build/file",
        "mkdir gone",
        "ln kept.txt target/link && echo x > target/link",
        "mv target elsewhere",
        "rm -rf target",
        "mv kept.txt target/kept.txt",
        "echo x > target/.servo.json",
        "git commit -q --allow-empty -m no",
    ] {
        let (ok, output) = shell(&executor, &main, command).await;
        assert!(!ok, "{command}: {output}");
    }
    let kept = std::fs::read_to_string(main.join("kept.txt")).expect("kept");
    assert_eq!(kept, "kept\n");
    let notes = scratch
        .parent()
        .expect("the session's folder")
        .join("scratch");
    std::fs::create_dir_all(&notes).expect("a folder");
    let write = "mkdir -p target/a && echo x > target/new && mv target/new target/a/new";
    let note = format!("echo x > {}/note", notes.display());
    for command in [write, &note, "git status"] {
        let (ok, output) = shell(&executor, &main, command).await;
        assert!(ok, "{command}: {output}");
    }
    let writable = executor.posture().writable_paths;
    assert!(writable.contains(&main.join("target")), "{writable:?}");
    assert!(!writable.contains(&main), "{writable:?}");
}

/// The bash that macOS comes with makes a file for each, where it runs when the folders of the
/// system are closed.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_bash_of_macos_has_here_documents_in_a_project_that_is_only_read() {
    let root = home_scratch("here-documents");
    let main = repository(root.path(), &[]);
    std::fs::create_dir(main.join("sub")).expect("a folder");
    let (context, _) = session_context(root.path(), &main);
    let read_only = context.with_read_only(true);
    let held = read_only
        .clone()
        .with_read_only_except(Some(vec![main.join("target")]));
    for context in [read_only, held] {
        let executor = MacosExecutorFactory.create(&context).expect("executor");
        let here = "/bin/bash -c $'cat <<E\\nhello\\nE'";
        for line in [here.to_owned(), format!("cd sub && {here}")] {
            let (ok, output) = shell(&executor, &main, &line).await;
            assert!(ok && output == "hello\n", "{line}: {output}");
        }
        for line in [
            "echo x > sh-thd-a",
            "echo x > sh-thd-1.txt",
            "echo x > my-sh-thd-1",
            "echo x > .git/sh-thd-1",
        ] {
            let (ok, output) = shell(&executor, &main, line).await;
            assert!(!ok, "{line}: {output}");
        }
    }
    let left = std::fs::read_dir(main.join("sub")).expect("a folder");
    assert_eq!(left.count(), 0);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_command_reaches_the_agent_of_the_owner_while_it_has_the_network() {
    let root = home_scratch("agent");
    let main = repository(root.path(), &[]);
    // The path of a socket has to be short.
    let sockets = tempfile::tempdir_in("/private/tmp").expect("a folder");
    let bound = |name: &str| {
        let socket = sockets.path().join(name);
        let listener = std::os::unix::net::UnixListener::bind(&socket).expect("a socket");
        (listener, socket)
    };
    let (_named, named) = bound("named");
    let (_other, other) = bound("other");
    let (context, _) = session_context(root.path(), &main);
    let context = context
        .with_policy(NetworkPolicy::default().with_mode(NetworkMode::Open))
        .with_ssh_agent(Some(named.clone()));
    let to = |socket: &Path| {
        let connect = "use IO::Socket::UNIX; IO::Socket::UNIX->new(Peer => shift) or exit 1";
        format!("/usr/bin/perl -e '{connect}' {}", shell_quote(socket))
    };
    let open = MacosExecutorFactory.create(&context).expect("executor");
    let (ok, output) = shell(&open, &main, &to(&named)).await;
    assert!(ok, "{output}");
    let (ok, output) = shell(&open, &main, "test -n \"$SSH_AUTH_SOCK\"").await;
    assert!(ok, "{output}");
    let held = context.with_read_only(true);
    let held = MacosExecutorFactory.create(&held).expect("executor");
    for (executor, socket) in [(&open, &other), (&held, &named)] {
        let (ok, output) = shell(executor, &main, &to(socket)).await;
        assert!(!ok, "{output}");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn no_grant_lets_a_read_only_session_write_its_project() {
    let root = home_scratch("read-only-grant");
    let main = repository(root.path(), &[]);
    std::fs::write(main.join("kept.txt"), "kept\n").expect("file");
    let above = main.parent().expect("root").to_path_buf();
    let outside = above.join("outside");
    std::fs::create_dir_all(&outside).expect("outside");
    let (executor, scratch) = read_only_in(root.path(), &main);

    let (status, denials) = run_granted(&executor, &main, "echo x > new.txt", None).await;
    assert!(!status.success());
    assert!(!denials.is_empty(), "no refusal was read");
    assert_eq!(executor.grant_for(&denials), None);

    let commands = [
        "echo x > new.txt".to_owned(),
        "echo x >> kept.txt".to_owned(),
        format!("mv -f {} {}", main.display(), above.join("moved").display()),
        // Another name for a project file, in a folder that can be written.
        format!(
            "ln kept.txt {0}/hard && echo x >> {0}/hard",
            scratch.display()
        ),
        format!(
            "ln -s {} {1}/way && echo x > {1}/way/new.txt",
            main.display(),
            scratch.display()
        ),
        format!(
            "echo x > {0}/built && mv -f {0}/built new.txt",
            scratch.display()
        ),
        // The preferences service runs outside the sandbox and writes for its callers.
        format!("defaults write {}/new key value", main.display()),
    ];
    let before = std::fs::read_dir(&main).expect("project").count();
    for grant in [
        None,
        write_to(&main),
        write_to(&main.join("new.txt")),
        write_to(&above),
        Some(Grant::Unsandboxed),
    ] {
        for command in &commands {
            let _ = std::fs::remove_file(scratch.join("way"));
            let (status, _) = run_granted(&executor, &main, command, grant.clone()).await;
            assert!(!status.success(), "{command} under {grant:?}");
        }
    }
    assert_eq!(std::fs::read_dir(&main).expect("project").count(), before);
    assert_eq!(
        std::fs::read_to_string(main.join("kept.txt")).expect("kept"),
        "kept\n"
    );

    // Read-only is about the project: the rest is granted as in any session.
    let write = format!("echo x > {}/a", outside.display());
    let (status, denials) = run_granted(&executor, &main, &write, None).await;
    assert!(!status.success());
    let offered = executor.grant_for(&denials).expect("a narrow grant");
    let (status, _) =
        run_granted(&executor, &main, &write, Some(Grant::Capabilities(offered))).await;
    assert!(status.success());
}

/// Beside the main checkout, inside it, and in the Servo home, which is where the
/// worktree plugin puts one.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_read_only_linked_worktree_cannot_change_itself_or_the_history_it_shares() {
    let root = home_scratch("read-only-linked");
    std::fs::create_dir_all(root.path().join("home/.servo/worktrees")).expect("dir");
    let main = repository(
        root.path(),
        &[
            "../beside",
            ".agents/inside",
            "../home/.servo/worktrees/kept",
        ],
    );
    let above = main.parent().expect("root").to_path_buf();
    for linked in [
        above.join("beside"),
        main.join(".agents/inside"),
        above.join("home/.servo/worktrees/kept"),
    ] {
        let at = linked.display();
        let (context, scratch) = session_context(root.path(), &linked);
        let update = "git update-ref refs/heads/moved HEAD && git update-ref -d refs/heads/moved";
        // The same command in a session that may write, so that what refuses it below
        // is read-only.
        let writes = MacosExecutorFactory.create(&context).expect("executor");
        let (ok, output) = shell(&writes, &linked, update).await;
        assert!(ok, "{at}: {output}");

        let (executor, _) = read_only_in(root.path(), &linked);
        let writable = executor.posture().writable_paths;
        assert_eq!(writable, kept_beside(&scratch), "{at}");
        let (ok, output) = shell(&executor, &linked, "git log --oneline").await;
        assert!(ok, "{at}: {output}");
        for command in [
            "git update-ref refs/heads/moved HEAD".to_owned(),
            "git commit -q --allow-empty -m no".to_owned(),
            "echo x | git hash-object -w --stdin".to_owned(),
            "echo x > new.txt".to_owned(),
            format!("echo x > {}/new.txt", main.display()),
            format!("echo x > {}/.git/worktrees/new", main.display()),
        ] {
            let (ok, output) = shell(&executor, &linked, &command).await;
            assert!(!ok, "{at}: {command}: {output}");
            for granted in [&above, &main, &main.join(".git"), &linked] {
                let mut spec = SpawnSpec::new("/bin/sh", &linked);
                spec.args = vec!["-c".to_owned(), command.clone()];
                spec.env = git_env();
                spec.grant = write_to(granted);
                let status = executor.spawn(spec).expect("spawn").wait().await;
                assert!(
                    !status.expect("wait").success(),
                    "{at}: {command} under {}",
                    granted.display()
                );
            }
        }
    }
}

/// Everything from the repository root down is the project, not only the directory
/// the session was started in.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_read_only_session_below_the_root_cannot_write_beside_itself() {
    let root = home_scratch("read-only-below");
    let main = repository(root.path(), &[]);
    let app = main.join("packages/app");
    std::fs::create_dir_all(&app).expect("app");
    let (executor, _) = read_only_in(root.path(), &app);

    let write = format!("echo x > {}/packages/new.txt", main.display());
    let (status, denials) = run_granted(&executor, &app, &write, None).await;
    assert!(!status.success());
    assert_eq!(executor.grant_for(&denials), None);
    let (status, _) = run_granted(&executor, &app, &write, write_to(&main)).await;
    assert!(!status.success());
}

#[cfg(target_os = "macos")]
#[test]
fn a_read_only_posture_names_only_what_can_be_written() {
    let root = home_scratch("read-only-posture");
    let main = repository(root.path(), &["../wt"]);
    let linked = main.parent().expect("root").join("wt");
    let (context, scratch) = session_context(root.path(), &linked);

    let posture = MacosExecutorFactory
        .posture(&context.clone().with_read_only(true))
        .expect("posture");
    assert_eq!(posture.writable_paths, kept_beside(&scratch));
    assert_eq!(posture.summary, READ_ONLY_SUMMARY);
    let (executor, _) = read_only_in(root.path(), &linked);
    assert_eq!(executor.posture().summary, READ_ONLY_SUMMARY);
    assert_eq!(executor.info().summary, READ_ONLY_SUMMARY);

    let posture = MacosExecutorFactory.posture(&context).expect("posture");
    assert!(posture.writable_paths.contains(&linked));
    assert_eq!(posture.summary, SUMMARY);
}

/// A temporary directory in the project is not a way around read-only.
#[test]
fn a_read_only_session_has_no_scratch_inside_its_project() {
    let (_dir, workspace) = canonical_scratch();
    let context = ExecutorContext::new(workspace.clone(), None, None, None, workspace.join("tmp"))
        .with_read_only(true);

    assert_eq!(
        Layout::from_context(&context).writable,
        Vec::<PathBuf>::new()
    );
}

#[test]
fn a_job_listen_rule_is_only_for_the_ports_passed() {
    let layout = Layout {
        writable: vec![PathBuf::from("/work")],
        protected: Vec::new(),
        read_deny: Vec::new(),
        readable: Vec::new(),
        readable_locks: Vec::new(),
        ssh: None,
        passages: crate::passages::Passages::default(),
        here_documents: None,
        caches: crate::caches::Caches::default(),
        own_session: None,
        redirected: None,
        own_folder: None,
        opened: Vec::new(),
        plugin_caches: None,
        scratch: Vec::new(),
        write_denied: Vec::new(),
        write_denied_entries: Vec::new(),
        write_denied_patterns: Vec::new(),
        locks: Vec::new(),
        only: None,
    };
    let profile = Profile {
        layout,
        policy: NetworkPolicy::default(),
        broker_port: None,
    };
    let rendered = profile.render(
        None,
        "t",
        None,
        Own {
            listen: &[5173, 3000],
            ..Own::default()
        },
    );
    assert!(rendered.contains("(allow network-bind (local tcp \"localhost:5173\"))"));
    assert!(rendered.contains("(allow network-inbound (local tcp \"localhost:5173\"))"));
    assert!(rendered.contains("(allow network-bind (local tcp \"localhost:3000\"))"));
    assert!(!rendered.contains("localhost:4000"));
    assert!(
        !profile
            .render(None, "t", None, Own::default())
            .contains("network-bind")
    );
}

#[test]
fn the_connect_list_adds_direct_local_rules_and_skips_servo_port_and_denied() {
    let layout = Layout {
        writable: vec![PathBuf::from("/work")],
        protected: Vec::new(),
        read_deny: Vec::new(),
        readable: Vec::new(),
        readable_locks: Vec::new(),
        ssh: None,
        passages: crate::passages::Passages::default(),
        here_documents: None,
        caches: crate::caches::Caches::default(),
        own_session: None,
        redirected: None,
        own_folder: None,
        opened: Vec::new(),
        plugin_caches: None,
        scratch: Vec::new(),
        write_denied: Vec::new(),
        write_denied_entries: Vec::new(),
        write_denied_patterns: Vec::new(),
        locks: Vec::new(),
        only: None,
    };
    let policy = NetworkPolicy::default()
        .with_connect(vec![3000, 5432, servo_agent_plugin_sdk::DEFAULT_WEB_PORT])
        .with_deny(vec![HostPort::parse("localhost:5432").expect("rule")]);
    let rendered = Profile {
        layout,
        policy,
        broker_port: None,
    }
    .render(None, "t", None, Own::default());
    assert!(rendered.contains("(allow network-outbound (remote ip \"localhost:3000\"))"));
    assert!(!rendered.contains("localhost:5432"));
    assert!(!rendered.contains("localhost:5470"));
}

#[test]
fn what_was_allowed_gives_nobody_a_port_of_the_web_interface() {
    let own = Own {
        listen: &[5173, 7612],
        web: &[5470, 7612],
        ..Own::default()
    };
    let network = NetworkPolicy::default().with_connect(vec![3000, 7612]);
    let rendered = Profile {
        layout: Layout::from_context(&ExecutorContext::new(
            PathBuf::from("/work"),
            None,
            None,
            None,
            PathBuf::from("/tmp/s"),
        )),
        policy: network,
        broker_port: None,
    }
    .render(None, "t", None, own);
    assert!(rendered.contains("localhost:5173") && rendered.contains("localhost:3000"));
    assert!(!rendered.contains("7612"), "{rendered}");
}

#[test]
fn the_broker_finds_nobody_at_a_port_of_the_web_interface() {
    let home = tempfile::tempdir().expect("a folder");
    let resolver = Resolver::without_web(Some(home.path().to_owned()));
    let finds = |host: &str, port| !resolver.resolve(host, port).expect("resolved").is_empty();
    assert!(finds("127.0.0.1", 7612));
    let folder = home.path().join(servo_agent_plugin_sdk::WEB_DIR);
    std::fs::create_dir(&folder).expect("made");
    std::fs::write(
        folder.join(servo_agent_plugin_sdk::WEB_PORTS_FILE),
        "[7612]",
    )
    .expect("written");
    for host in [
        "localhost",
        "127.0.0.1",
        "::1",
        "::ffff:127.0.0.1",
        "0.0.0.0",
    ] {
        assert!(!finds(host, 7612) && !finds(host, 5470), "{host}");
    }
    assert!(finds("127.0.0.1", 7613) && finds("192.0.2.1", 7612));
}

/// With the whole network, which lets every command listen and connect.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn no_command_is_at_a_port_of_the_web_interface() {
    let root = home_scratch("web-ports");
    let work = root.path().join("work");
    let folder = root
        .path()
        .join("home/.servo")
        .join(servo_agent_plugin_sdk::WEB_DIR);
    std::fs::create_dir_all(&work).expect("work");
    std::fs::create_dir_all(&folder).expect("home");
    let context = context_in(root.path(), &work)
        .with_policy(NetworkPolicy::default().with_mode(NetworkMode::Open));
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    let on = TcpListener::bind(("127.0.0.1", 0)).expect("a server");
    let port = on.local_addr().expect("address").port();
    let connects = |host: &str| format!("/usr/bin/nc -z -w 2 {host} {port}");
    let (is_let, said) = shell(&executor, &work, &connects("127.0.0.1")).await;
    assert!(is_let, "before the port is Servo's: {said}");

    // It is read for each command, so one that starts later is kept off.
    let [free] = free_ports();
    std::fs::write(
        folder.join(servo_agent_plugin_sdk::WEB_PORTS_FILE),
        format!("[{port},{free}]"),
    )
    .expect("written");
    for refused in [
        connects("127.0.0.1"),
        connects("::ffff:127.0.0.1"),
        format!("/usr/bin/nc -l 127.0.0.1 {free}"),
        format!("/usr/bin/nc -l ::1 {free}"),
        format!("/usr/bin/nc -l {free}"),
    ] {
        let run = shell(&executor, &work, &refused);
        let (is_let, _) = tokio::time::timeout(std::time::Duration::from_secs(20), run)
            .await
            .unwrap_or_else(|_| panic!("`{refused}` was let through"));
        assert!(!is_let, "`{refused}` was let through");
    }
}

/// A spawn of `line` that may listen on `ports`.
#[cfg(target_os = "macos")]
fn listens(cwd: &Path, line: &str, ports: &[u16]) -> SpawnSpec {
    let mut spec = SpawnSpec::new("/bin/sh", cwd).with_listen(ports.to_vec());
    spec.args = vec!["-c".to_owned(), line.to_owned()];
    spec
}

/// `count` ports that nothing listens on.
#[cfg(target_os = "macos")]
fn free_ports<const COUNT: usize>() -> [u16; COUNT] {
    let held = [(); COUNT].map(|()| std::net::TcpListener::bind(("127.0.0.1", 0)).expect("port"));
    held.map(|held| held.local_addr().expect("address").port())
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_job_listens_on_the_ports_it_names_and_on_no_other() {
    let root = home_scratch("listen");
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).expect("work");
    let executor = executor_in(root.path(), &work);
    let [named, second, other] = free_ports();

    let mut server = executor
        .spawn(listens(
            &work,
            &format!("exec /usr/bin/nc -l 127.0.0.1 {named}"),
            &[named, second],
        ))
        .expect("spawn");
    let found = found_on(&executor, &[second, named]).await;
    assert_eq!(found.port, named);
    assert!(found.loopback, "{found:?}");
    server
        .signal_group(servo_agent_plugin_sdk::Signal::Kill)
        .expect("kill");
    server.wait().await.expect("wait");

    for refused in [
        format!("/usr/bin/nc -l 127.0.0.1 {other}"),
        format!("/usr/bin/nc -u -l 127.0.0.1 {second}"),
    ] {
        let mut child = executor
            .spawn(listens(&work, &refused, &[named, second]))
            .expect("spawn");
        let status = tokio::time::timeout(std::time::Duration::from_secs(20), child.wait())
            .await
            .unwrap_or_else(|_| panic!("`{refused}` was let through"))
            .expect("wait");
        assert!(!status.success(), "`{refused}` was let through");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_server_on_every_address_is_found_whichever_port_it_took() {
    let root = home_scratch("listen-all");
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).expect("work");
    let executor = executor_in(root.path(), &work);
    let ports: [u16; 2] = free_ports();

    for open in ports {
        let mut server = executor
            .spawn(listens(
                &work,
                &format!("exec /usr/bin/nc -l {open}"),
                &ports,
            ))
            .expect("spawn");
        let found = found_on(&executor, &ports).await;
        assert_eq!(found.port, open);
        assert!(!found.loopback, "{found:?}");
        server
            .signal_group(servo_agent_plugin_sdk::Signal::Kill)
            .expect("kill");
        server.wait().await.expect("wait");
    }
}

/// What a build fetches can be kept, and nothing that a program outside the sandbox runs can
/// be changed.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn package_caches_can_be_written_and_what_runs_elsewhere_cannot() {
    let root = home_scratch("caches");
    let home = normalized(root.path());
    let work = home.join("work");
    for folder in ["work", ".cargo/bin", ".cargo/registry", ".npm"] {
        std::fs::create_dir_all(home.join(folder)).expect("folder");
    }
    let mut context = ExecutorContext::new(
        work.clone(),
        Some(home.clone()),
        Some(home.join(".servo")),
        None,
        home.join("tmp"),
    );
    context.policy = policy(NetworkMode::Open, &[], &[]);
    let executor = MacosExecutorFactory.create(&context).expect("executor");
    let own = home.join(".servo/package-cache");
    let cargo = home.join(".cargo");
    let writes = async |line: String, offline: bool| {
        let mut spec = SpawnSpec::new("/bin/sh", &work).with_offline(offline);
        spec.args = vec!["-c".to_owned(), line];
        let mut child = executor.spawn(spec).expect("spawn");
        child.wait().await.expect("wait").success()
    };
    for allowed in [
        "mkdir -p \"$npm_config_cache/a\" && echo 1 > \"$npm_config_cache/a/b\"".to_owned(),
        "mkdir -p \"$GOMODCACHE\" && echo 1 > \"$GOMODCACHE/a\"".to_owned(),
    ] {
        assert!(writes(allowed.clone(), false).await, "{allowed}");
        assert!(!writes(allowed.clone(), true).await, "{allowed}, offline");
    }
    assert!(own.join("npm/a/b").is_file());
    for refused in [
        format!("echo 1 > {}/registry/a", cargo.display()),
        format!("mkdir {}/git", cargo.display()),
        format!("echo 1 > {}/.package-cache", cargo.display()),
        format!("echo 1 > {}/bin/cargo", cargo.display()),
        format!("echo 1 > {}/config.toml", cargo.display()),
        format!("echo 1 > {}/credentials.toml", cargo.display()),
        format!("echo 1 > {}/.npm/a", home.display()),
        format!("mv {} {}/elsewhere", own.display(), work.display()),
        format!(
            "rm -rf {0} && ln -s {1} {0}",
            own.display(),
            cargo.display()
        ),
    ] {
        assert!(!writes(refused.clone(), false).await, "{refused}");
    }
    assert!(own.is_dir() && !own.is_symlink());
}

/// A build that goes on without Cargo's lock is not asked about, and one that needs a new crate
/// is asked about once, for all that fetching takes.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn one_grant_is_enough_to_fetch_a_crate() {
    let root = home_scratch("crates");
    let home = normalized(root.path());
    let work = home.join("work");
    let cargo = home.join(".cargo");
    for folder in [&work, &cargo.join("registry"), &cargo.join("bin")] {
        std::fs::create_dir_all(folder).expect("folder");
    }
    let mut context = ExecutorContext::new(
        work.clone(),
        Some(home.clone()),
        Some(home.join(".servo")),
        None,
        home.join("tmp"),
    )
    .with_reads_denials(true);
    context.policy = policy(NetworkMode::Open, &[], &[]);
    let executor = MacosExecutorFactory.create(&context).expect("executor");

    let lock = format!("echo 1 > {}/.package-cache", cargo.display());
    let (status, denials) = run_granted(&executor, &work, &lock, None).await;
    assert!(!status.success());
    assert_eq!(denials, []);
    let mark = format!("/usr/bin/xattr -w a b {}/registry", cargo.display());
    let (status, denials) = run_granted(&executor, &work, &mark, None).await;
    assert!(!status.success());
    assert_eq!(denials, []);

    let fetch = format!(
        "{lock}; cd {} && mkdir -p registry/src/a && echo 1 > registry/src/a/lib.rs",
        cargo.display()
    );
    let (status, denials) = run_granted(&executor, &work, &fetch, None).await;
    assert!(!status.success());
    let offered = executor.grant_for(&denials).expect("a narrow grant");
    let grant = Some(Grant::Capabilities(offered));
    let (status, denials) = run_granted(&executor, &work, &fetch, grant.clone()).await;
    assert!(status.success(), "{denials:?}");
    assert!(cargo.join(".package-cache").is_file());

    for closed in ["bin/cargo", "config.toml"] {
        let line = format!("echo 1 > {}/{closed}", cargo.display());
        let (status, _) = run_granted(&executor, &work, &line, grant.clone()).await;
        assert!(!status.success(), "{closed}");
    }
}

/// The first listener on one of `ports`, once there is one.
#[cfg(target_os = "macos")]
async fn found_on(executor: &Arc<dyn Executor>, ports: &[u16]) -> servo_agent_plugin_sdk::Listener {
    let looked = async {
        loop {
            if let Some(found) = executor.listening(ports).expect("looked up").pop() {
                return found;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), looked)
        .await
        .expect("the server listens")
}

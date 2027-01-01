use super::*;
use crate::{HostPort, NetworkMode, canonical_ip};

fn rule(value: &str) -> HostPort {
    HostPort::parse(value).expect("a valid rule")
}

#[test]
fn host_port_parses_and_normalizes_rules() {
    assert_eq!(
        rule("Example.COM:443"),
        HostPort {
            host: "example.com".to_owned(),
            port: Some(443)
        }
    );
    assert_eq!(rule("example.com.").host, "example.com");
    assert_eq!(rule("example.com").port, None);
    assert_eq!(rule("*.Trusted.Test:8443").host, "*.trusted.test");
    assert_eq!(rule("[2001:DB8::1]:443").host, "2001:db8::1");
    assert_eq!(rule("2001:db8::1").port, None);
    assert_eq!(
        rule("::1:443"),
        HostPort {
            host: "::1:443".to_owned(),
            port: None
        },
        "an unbracketed IPv6 literal is a host, never a host and port"
    );
    assert_eq!(rule("[::1]:443").port, Some(443));
    assert_eq!(rule("127.0.0.1:80").port, Some(80));
    assert_eq!(rule("localhost").host, "localhost");
}

#[test]
fn ip_literals_are_canonicalized_and_match_across_spellings() {
    let loopback = rule("[0:0:0:0:0:0:0:1]:443");
    assert_eq!(loopback.host, "::1");
    assert_eq!(loopback.to_string(), "[::1]:443");
    assert!(loopback.matches("::1", 443));
    assert!(loopback.matches("0:0:0:0:0:0:0:1", 443));
    assert!(loopback.matches("[0:0:0:0:0:0:0:1]", 443));
    assert!(!loopback.matches("::1", 80));

    let long = rule("[2001:0DB8:0000:0000:0000:0000:0000:0001]");
    assert_eq!(long.host, "2001:db8::1");
    assert_eq!(long.to_string(), "2001:db8::1");
    assert!(long.matches("2001:0db8:0:0:0:0:0:1", 8443));
    assert!(long.matches("2001:DB8::1", 80));

    let unbracketed = rule("2001:0DB8:0:0:0:0:0:1");
    assert_eq!(unbracketed.host, "2001:db8::1");

    let ipv4 = rule("[127.0.0.1]:80");
    assert_eq!(ipv4.host, "127.0.0.1");
    assert!(ipv4.matches("127.0.0.1", 80));

    let mapped = rule("[::ffff:127.0.0.1]:8080");
    assert_eq!(mapped.host, "127.0.0.1");
    assert_eq!(mapped.to_string(), "127.0.0.1:8080");
    assert_eq!(
        mapped.ip_literal(),
        Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
    );
    assert!(mapped.matches("127.0.0.1", 8080));
    assert!(rule("127.0.0.1:8080").matches("::ffff:127.0.0.1", 8080));
    assert_eq!(rule("[::ffff:7f00:1]").host, "127.0.0.1");

    let mapped_policy = NetworkPolicy {
        mode: NetworkMode::Allowlist,
        allow: vec![rule("[::ffff:127.0.0.1]:8080")],
        deny: vec![rule("127.0.0.1:8080")],
        listen: Vec::new(),
        connect: Vec::new(),
    };
    assert!(!mapped_policy.allows("[::ffff:127.0.0.1]", 8080));
    assert_eq!(
        mapped_policy.ip_denial_reason(
            std::net::IpAddr::V6("::ffff:127.0.0.1".parse().expect("mapped")),
            8080
        ),
        Some("deny rule")
    );

    let policy = NetworkPolicy {
        mode: NetworkMode::Allowlist,
        allow: vec![rule("[2001:0DB8::1]:443")],
        deny: vec![rule("[0:0:0:0:0:0:0:1]:443")],
        listen: Vec::new(),
        connect: Vec::new(),
    };
    assert!(policy.allows("2001:db8:0:0:0:0:0:1", 443));
    assert_eq!(
        policy.denial_reason("0:0:0:0:0:0:0:1", 443),
        Some("deny rule")
    );
}

#[test]
fn ip_literal_rules_are_distinguished_from_hostnames() {
    assert_eq!(
        rule("127.0.0.1:80").ip_literal(),
        Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
    );
    assert_eq!(
        rule("[2001:0DB8::1]:443").ip_literal(),
        Some(std::net::IpAddr::V6("2001:0db8::1".parse().expect("addr")))
    );
    assert_eq!(rule("localhost:80").ip_literal(), None);
    assert_eq!(rule("*.example.com:80").ip_literal(), None);
    let policy = NetworkPolicy {
        mode: NetworkMode::Allowlist,
        allow: vec![rule("localhost:80"), rule("127.0.0.1:80")],
        deny: vec![rule("blocked.test:80")],
        listen: Vec::new(),
        connect: Vec::new(),
    };
    assert!(policy.has_hostname_deny());
    assert_eq!(
        policy.ip_denial_reason(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 80),
        None
    );
    let policy = NetworkPolicy {
        mode: NetworkMode::Allowlist,
        allow: vec![rule("localhost:80")],
        deny: vec![rule("127.0.0.1:80")],
        listen: Vec::new(),
        connect: Vec::new(),
    };
    assert!(!policy.has_hostname_deny());
    assert_eq!(
        policy.ip_denial_reason(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 80),
        Some("deny rule")
    );
    assert_eq!(
        policy.ip_denial_reason(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 81),
        None
    );
    assert_eq!(
        policy.ip_denial_reason(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 80),
        None
    );
}

#[test]
fn posture_from_executor_preserves_the_executors_own_report() {
    use crate::executor::{Executor, ExecutorInfo, SpawnSpec};
    struct Fake;
    impl Executor for Fake {
        fn id(&self) -> &str {
            "fake"
        }
        fn info(&self) -> ExecutorInfo {
            ExecutorInfo::new(true, "fake summary")
        }
        fn spawn(&self, _: SpawnSpec) -> crate::Result<Box<dyn crate::executor::ExecChild>> {
            Err(crate::Error::Process("unused".to_owned()))
        }
        fn posture(&self) -> SandboxPosture {
            SandboxPosture {
                executor: String::new(),
                available: false,
                sandboxed: false,
                summary: String::new(),
                workspace: Some(PathBuf::from("/work")),
                writable_paths: vec![PathBuf::from("/work/tmp")],
                protected_paths: vec![PathBuf::from("/home/me/.ssh")],
                network: NetworkPolicy {
                    mode: NetworkMode::Off,
                    allow: Vec::new(),
                    deny: Vec::new(),
                    listen: Vec::new(),
                    connect: Vec::new(),
                },
                egress_broker: None,
                hosted_boundary_outside_containment: false,
                escalation_grants: 0,
                keeps_read_only: false,
            }
        }
    }
    let posture = SandboxPosture::from_executor(&Fake, true);
    assert_eq!(posture.executor, "fake");
    assert!(posture.available);
    assert!(posture.sandboxed);
    assert_eq!(posture.summary, "fake summary");
    assert_eq!(posture.workspace, Some(PathBuf::from("/work")));
    assert_eq!(posture.writable_paths, vec![PathBuf::from("/work/tmp")]);
    assert_eq!(
        posture.protected_paths,
        vec![PathBuf::from("/home/me/.ssh")]
    );
    assert_eq!(posture.network.mode, NetworkMode::Off);
    assert!(posture.egress_broker.is_none());
    assert!(!posture.hosted_boundary_outside_containment);
}

#[test]
fn host_port_rejects_malformed_and_injected_rules() {
    for bad in [
        "",
        ":443",
        "example.com:",
        "example.com:0",
        "example.com:65536",
        "example.com:port",
        "*.",
        "*.example..com",
        "example.com..",
        "http://example.com",
        "example.com/path",
        "bad host",
        "bad\nhost",
        "-bad.example.com",
        "bad-.example.com",
        "[2001:db8::1",
        "[2001:db8::1]:bad",
        "::1:zzzz",
    ] {
        assert!(HostPort::parse(bad).is_none(), "{bad:?} should be rejected");
    }
}

#[test]
fn wildcard_matches_strict_subdomains_only() {
    let wildcard = rule("*.example.com");
    assert!(wildcard.matches("api.example.com", 443));
    assert!(wildcard.matches("a.b.example.com.", 443));
    assert!(!wildcard.matches("example.com", 443));
    assert!(!wildcard.matches("evilexample.com", 443));
    let exact = rule("example.com:443");
    assert!(exact.matches("EXAMPLE.com", 443));
    assert!(!exact.matches("example.com", 80));
    let any_port = rule("example.com");
    assert!(any_port.matches("example.com", 80));
    assert!(any_port.matches("example.com", 443));
}

#[test]
fn deny_beats_allow_for_the_same_destination() {
    let policy = NetworkPolicy {
        mode: NetworkMode::Allowlist,
        allow: vec![rule("*.example.com"), rule("blocked.example.com:443")],
        deny: vec![rule("blocked.example.com")],
        listen: Vec::new(),
        connect: Vec::new(),
    };
    assert!(!policy.allows("blocked.example.com", 443));
    assert_eq!(
        policy.denial_reason("blocked.example.com", 443),
        Some("deny rule")
    );
    assert!(policy.allows("api.example.com", 443));
    assert_eq!(policy.denial_reason("api.example.com", 443), None);
    assert_eq!(
        policy.denial_reason("other.test", 443),
        Some("not on allowlist")
    );
}

#[test]
fn off_denies_everything_and_open_allows_unless_denied() {
    let off = NetworkPolicy {
        mode: NetworkMode::Off,
        allow: vec![rule("example.com")],
        deny: Vec::new(),
        listen: Vec::new(),
        connect: Vec::new(),
    };
    assert!(!off.allows("example.com", 443));
    assert_eq!(off.denial_reason("example.com", 443), Some("network off"));
    let open = NetworkPolicy {
        mode: NetworkMode::Open,
        allow: Vec::new(),
        deny: vec![rule("blocked.test")],
        listen: Vec::new(),
        connect: Vec::new(),
    };
    assert!(open.allows("example.com", 443));
    assert_eq!(open.denial_reason("blocked.test", 80), Some("deny rule"));
}

#[test]
fn effective_allow_drops_rules_wholly_shadowed_by_a_deny() {
    let policy = NetworkPolicy {
        mode: NetworkMode::Allowlist,
        allow: vec![
            rule("example.com:443"),
            rule("*.trusted.test"),
            rule("*.blocked.test"),
            rule("api.example.com"),
        ],
        deny: vec![
            rule("example.com"),
            rule("*.blocked.test"),
            rule("api.example.com:443"),
        ],
        listen: Vec::new(),
        connect: Vec::new(),
    };
    assert_eq!(
        policy.effective_allow(),
        vec![rule("*.trusted.test"), rule("api.example.com")],
        "a port-specific deny leaves the wildcard allow rule in place"
    );
}

#[test]
fn network_mode_parses_aliases_and_rejects_unknown() {
    assert_eq!(NetworkMode::parse("deny"), Some(NetworkMode::Off));
    assert_eq!(NetworkMode::parse("OFF"), Some(NetworkMode::Off));
    assert_eq!(
        NetworkMode::parse("Allowlist"),
        Some(NetworkMode::Allowlist)
    );
    assert_eq!(NetworkMode::parse("open"), Some(NetworkMode::Open));
    assert_eq!(NetworkMode::parse("sometimes"), None);
    assert_eq!(NetworkMode::default(), NetworkMode::Off);
}

#[test]
fn a_connect_listed_local_port_is_reachable_and_never_servos_own() {
    let policy = NetworkPolicy::default().with_connect(vec![3000, DEFAULT_WEB_PORT]);
    for host in ["localhost", "127.0.0.1", "::1", "::ffff:127.0.0.1"] {
        assert!(policy.connect_allows(host, 3000), "{host}");
        assert!(policy.allows(host, 3000), "{host}");
    }
    assert!(!policy.connect_allows("127.0.0.1", 3001));
    assert!(!policy.connect_allows("evil.test", 3000));
    assert!(!policy.connect_allows("localhost", DEFAULT_WEB_PORT));
    assert!(!policy.allows("localhost", DEFAULT_WEB_PORT));
    assert_eq!(policy.denial_reason("localhost", 3000), None);
    assert_eq!(policy.connect_ports(), vec![3000]);
}

#[test]
fn a_deny_rule_wins_over_a_connect_listed_port() {
    let policy = NetworkPolicy {
        mode: NetworkMode::Off,
        allow: Vec::new(),
        deny: vec![rule("localhost:3000")],
        listen: Vec::new(),
        connect: vec![3000],
    };
    assert!(!policy.connect_allows("localhost", 3000));
    assert!(!policy.connect_allows("127.0.0.1", 3000));
    assert_eq!(policy.connect_ports(), Vec::<u16>::new());
    assert!(policy.denial_reason("localhost", 3000).is_some());
}

#[test]
fn servo_own_port_is_refused_even_when_an_allow_rule_names_it() {
    let policy = NetworkPolicy {
        mode: NetworkMode::Allowlist,
        allow: vec![rule("localhost:5470")],
        deny: Vec::new(),
        listen: Vec::new(),
        connect: Vec::new(),
    };
    assert!(!policy.allows("localhost", DEFAULT_WEB_PORT));
    assert!(!policy.allows("127.0.0.1", DEFAULT_WEB_PORT));
}

#[test]
fn the_web_interface_keeps_the_ports_it_was_at() {
    let home = tempfile::tempdir().expect("a folder");
    assert_eq!(web_ports(None), [DEFAULT_WEB_PORT]);
    assert_eq!(web_ports(Some(home.path())), [DEFAULT_WEB_PORT]);
    let folder = home.path().join(WEB_DIR);
    std::fs::create_dir(&folder).expect("made");
    std::fs::write(folder.join(WEB_PORTS_FILE), "[7612, 5470]").expect("written");
    assert_eq!(web_ports(Some(home.path())), [DEFAULT_WEB_PORT, 7612]);
}

#[test]
fn a_job_listens_on_no_port_that_it_could_not_be_allowed() {
    let web = [DEFAULT_WEB_PORT, 7612];
    let said = |ports: &[u16]| check_listen(ports, &web).map_err(|error| error.to_string());
    assert_eq!(said(&[8000, 8001, 8002, 8003]), Ok(()));
    for (ports, why) in [
        (&[8000, 8000][..], "port 8000 was named twice"),
        (&[0], "a job may not listen on port 0"),
        (
            &[80],
            "port 80 is below 1024, which a job may not listen on",
        ),
        (
            &[7612],
            "port 7612 is Servo's own, which a job may not listen on",
        ),
        (
            &[8000, 8001, 8002, 8003, 8004],
            "a job may listen on at most 4 ports",
        ),
    ] {
        let refused = said(ports).expect_err("refused");
        assert!(refused.ends_with(why), "{refused}");
    }
}

#[test]
fn what_steers_git_is_known_by_where_it_is() {
    let is = |path: &str| steers_git(Path::new(path));
    for path in [
        ".git/config",
        "a/.git/config.worktree",
        "tools/x.git/hooks/pre-commit",
        ".git/modules/a/config",
        ".git/modules/a/b/hooks",
        ".git/worktrees/one/config.worktree",
    ] {
        assert!(is(path), "{path}");
    }
    for path in [
        "config",
        ".git",
        "tools/x.git/sub/config",
        ".git/refs/heads/config",
        ".git/worktrees/config",
        "x.github/config",
    ] {
        assert!(!is(path), "{path}");
    }
}

#[test]
fn an_address_is_the_same_one_behind_a_translating_network() {
    let policy = NetworkPolicy {
        deny: vec![rule("203.0.113.7")],
        ..NetworkPolicy::default()
    };
    for address in ["203.0.113.7", "::ffff:203.0.113.7", "64:ff9b::cb00:7107"] {
        let address = address.parse().expect("an address");
        assert_eq!(canonical_ip(address).to_string(), "203.0.113.7");
        assert!(policy.ip_denial_reason(address, 443).is_some(), "{address}");
    }
    let other = "64:ff9b:1::cb00:7107".parse().expect("an address");
    assert_eq!(canonical_ip(other), other);
}

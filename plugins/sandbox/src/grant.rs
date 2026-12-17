//! The narrowest grant that gets past a set of refusals without lifting a
//! protection.

use std::path::{Path, PathBuf};

use servo_agent_sdk::{Capabilities, Denial, HostPort, NetworkGrant, NetworkMode, NetworkPolicy};

/// The operation of a refusal the egress broker made, whose target is
/// `host:port`. The kernel has no such operation.
pub(crate) const PROXY_REFUSAL: &str = "network-proxy";

/// The DNS socket, which the open profile allows: it is all the kernel names
/// when a command looks a host up with the network off.
pub(crate) const DNS_SOCKET: &str = "/private/var/run/mDNSResponder";

/// What the profile enforces, as far as choosing a grant needs it.
pub(crate) struct Rules<'a> {
    pub writable: &'a [PathBuf],
    pub protected: &'a [PathBuf],
    pub write_denied: &'a [PathBuf],
    pub write_denied_entries: &'a [PathBuf],
    pub home: Option<&'a Path>,
    pub policy: &'a NetworkPolicy,
}

/// The grant that answers every one of `denials`, or `None` when any of them
/// cannot be answered without lifting a protection or a deny rule.
///
/// The profile emits granted paths before its protections, so this decides only
/// what is worth offering: the kernel still enforces them.
pub(crate) fn narrow_grant(rules: &Rules<'_>, denials: &[Denial]) -> Option<Capabilities> {
    let mut grant = Capabilities::default();
    let mut hosts = Vec::new();
    for denial in denials {
        let operation = denial.operation.as_str();
        if operation == PROXY_REFUSAL {
            hosts.push(host(rules.policy, &denial.target)?);
        } else if operation.starts_with("file-write") {
            let path = writable_folder(rules, Path::new(&denial.target))?;
            if !grant.write.contains(&path) {
                grant.write.push(path);
            }
        } else if operation.starts_with("network-") {
            open_network(rules.policy, &denial.target)?;
            grant.network = Some(NetworkGrant::Open);
        } else {
            // Reads are refused only on protected paths.
            return None;
        }
    }
    if !hosts.is_empty() {
        hosts.dedup();
        grant.network = Some(NetworkGrant::Hosts(hosts));
    }
    (!grant.is_empty()).then_some(grant)
}

fn writable_folder(rules: &Rules<'_>, path: &Path) -> Option<String> {
    // A write refused inside a writable root was refused by a protection.
    let guarded = !path.is_absolute()
        || rules
            .writable
            .iter()
            .chain(rules.protected)
            .chain(rules.write_denied)
            .any(|root| path.starts_with(root))
        || rules.write_denied_entries.iter().any(|entry| entry == path);
    if guarded {
        return None;
    }
    // The folder, so that the lock and temporary files written beside a path are
    // covered too, unless that folder is the home directory or holds it.
    let folder = path.parent().filter(|folder| {
        folder.parent().is_some() && !rules.home.is_some_and(|home| home.starts_with(folder))
    });
    folder.unwrap_or(path).to_str().map(str::to_owned)
}

fn host(policy: &NetworkPolicy, target: &str) -> Option<String> {
    let rule = HostPort::parse(target)?;
    let port = rule.port?;
    let refused_anyway = policy.has_hostname_deny()
        || policy
            .deny
            .iter()
            .any(|deny| deny.matches(&rule.host, port));
    (!refused_anyway).then(|| rule.to_string())
}

fn open_network(policy: &NetworkPolicy, target: &str) -> Option<()> {
    let unix_socket = target.starts_with('/') && target != DNS_SOCKET;
    (policy.mode == NetworkMode::Off && policy.deny.is_empty() && !unix_socket).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_agent_sdk::HostPort;

    struct Fixture {
        writable: Vec<PathBuf>,
        protected: Vec<PathBuf>,
        entries: Vec<PathBuf>,
        policy: NetworkPolicy,
    }

    impl Fixture {
        fn new(mode: NetworkMode) -> Self {
            Self {
                writable: vec![PathBuf::from("/work"), PathBuf::from("/private/tmp")],
                protected: vec![PathBuf::from("/home/me/.ssh")],
                entries: vec![PathBuf::from("/home/me")],
                policy: NetworkPolicy {
                    mode,
                    allow: Vec::new(),
                    deny: Vec::new(),
                },
            }
        }

        fn grant(&self, denials: &[(&str, &str)]) -> Option<Capabilities> {
            let denials: Vec<Denial> = denials
                .iter()
                .map(|(operation, target)| Denial::new(*operation, *target))
                .collect();
            narrow_grant(
                &Rules {
                    writable: &self.writable,
                    protected: &self.protected,
                    write_denied: &[],
                    write_denied_entries: &self.entries,
                    home: Some(Path::new("/home/me")),
                    policy: &self.policy,
                },
                &denials,
            )
        }
    }

    fn write(paths: &[&str]) -> Option<Capabilities> {
        Some(Capabilities {
            write: paths.iter().map(|path| (*path).to_owned()).collect(),
            network: None,
        })
    }

    #[test]
    fn a_refused_write_grants_its_folder_once() {
        let fixture = Fixture::new(NetworkMode::Off);

        let grant = fixture.grant(&[
            ("file-write-create", "/opt/out/a.lock"),
            ("file-write-data", "/opt/out/a"),
        ]);

        assert_eq!(grant, write(&["/opt/out"]));
    }

    #[test]
    fn a_folder_too_broad_to_grant_leaves_only_the_path() {
        let fixture = Fixture::new(NetworkMode::Off);

        for path in ["/home/me/.zshrc", "/toplevel", "/home/other"] {
            assert_eq!(
                fixture.grant(&[("file-write-create", path)]),
                write(&[path]),
                "{path}"
            );
        }
    }

    #[test]
    fn a_protection_is_never_granted() {
        let fixture = Fixture::new(NetworkMode::Off);

        for denials in [
            // A protected path, read or written.
            vec![("file-read-data", "/home/me/.ssh/id_rsa")],
            vec![("file-write-create", "/home/me/.ssh/authorized_keys")],
            // Inside a writable root, so a protection is what refused it.
            vec![("file-write-create", "/work/.git/hooks/pre-commit")],
            // Renaming or removing what holds a protected path.
            vec![("file-write-unlink", "/home/me")],
            // One ungrantable refusal withholds the whole offer.
            vec![
                ("file-write-create", "/opt/out/a"),
                ("file-read-data", "/home/me/.ssh/id_rsa"),
            ],
            vec![("file-write-create", "not-absolute")],
        ] {
            assert_eq!(fixture.grant(&denials), None, "{denials:?}");
        }
        assert_eq!(fixture.grant(&[]), None);
    }

    #[test]
    fn with_the_network_off_an_ip_refusal_opens_the_network() {
        let mut fixture = Fixture::new(NetworkMode::Off);
        let open = Some(Capabilities {
            write: Vec::new(),
            network: Some(NetworkGrant::Open),
        });

        for (operation, target) in [
            ("network-outbound", "/private/var/run/mDNSResponder"),
            ("network-outbound", "remote:*:443"),
            ("network-bind", "local:*:8080"),
        ] {
            assert_eq!(fixture.grant(&[(operation, target)]), open, "{target}");
        }
        // Another program's socket stays closed with the network open.
        assert_eq!(
            fixture.grant(&[("network-outbound", "/private/var/run/docker.sock")]),
            None
        );
        // Opening the network would drop a deny rule.
        fixture.policy.deny = vec![HostPort::parse("evil.test").expect("rule")];
        assert_eq!(fixture.grant(&[("network-outbound", "remote:*:443")]), None);
    }

    #[test]
    fn in_allowlist_mode_only_the_brokers_refusals_can_be_granted() {
        let mut fixture = Fixture::new(NetworkMode::Allowlist);
        fixture.policy.deny = vec![HostPort::parse("10.0.0.1").expect("rule")];

        assert_eq!(
            fixture.grant(&[
                (PROXY_REFUSAL, "crates.io:443"),
                (PROXY_REFUSAL, "[::1]:8080"),
            ]),
            Some(Capabilities {
                write: Vec::new(),
                network: Some(NetworkGrant::Hosts(vec![
                    "crates.io:443".to_owned(),
                    "[::1]:8080".to_owned()
                ])),
            })
        );
        assert_eq!(fixture.grant(&[(PROXY_REFUSAL, "10.0.0.1:80")]), None);
        assert_eq!(
            fixture.grant(&[("network-outbound", "remote:*:22")]),
            None,
            "a client that ignores the proxy cannot be allowlisted"
        );
        fixture.policy.deny = vec![HostPort::parse("evil.test").expect("rule")];
        assert_eq!(
            fixture.grant(&[(PROXY_REFUSAL, "crates.io:443")]),
            None,
            "a tunnel stays refused while a hostname deny rule exists"
        );
    }
}

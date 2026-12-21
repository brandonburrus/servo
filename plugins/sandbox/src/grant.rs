//! The narrowest grant that gets past a set of refusals without lifting a
//! protection.

use std::path::{Path, PathBuf};

use servo_agent_sdk::{Capabilities, Denial, HostPort, NetworkGrant, NetworkPolicy, PROJECT_FILE};

/// The operation of a refusal the egress broker made, whose target is
/// `host:port`. The kernel has no such operation.
pub(crate) const PROXY_REFUSAL: &str = "network-proxy";

/// The operation of a destination the broker will refuse whatever is granted: a
/// deny rule covers it, or what it resolves to.
pub(crate) const PROXY_DENIED: &str = "proxy-denied";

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
        if denial.target == "/dev/tty" {
            // The terminal is never a narrow grant: a command must not be
            // handed the approval surface or clipboard back on a rerun.
            continue;
        }
        if operation == PROXY_DENIED {
            return None;
        }
        if operation == PROXY_REFUSAL {
            hosts.push(host(rules.policy, &denial.target)?);
        } else if operation.starts_with("file-write") {
            let path = writable_folder(rules, Path::new(&denial.target))?;
            if !grant.write.contains(&path) {
                grant.write.push(path);
            }
        } else if operation.starts_with("network-") {
            // An open network is never auto-granted: the kernel cannot narrow
            // it to the configured hosts, so a refusal stays a refusal.
            return None;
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
    // Shared temporary directories are never a writable root, and the fallback
    // dispatcher socket directory lives in one: no grant is offered there.
    if super::is_shared_temp(path) {
        return None;
    }
    let roots = || {
        rules
            .writable
            .iter()
            .chain(rules.protected)
            .chain(rules.write_denied)
    };
    // Write access to a folder is also the right to rename it, and what it holds
    // goes along to a name no rule matches.
    let holds = |folder: &Path| {
        roots().any(|root| root.starts_with(folder))
            || rules.home.is_some_and(|home| home.starts_with(folder))
    };
    // A write refused inside a writable root was refused by a protection.
    // Git decides what to run from its own directories, wherever a repository
    // keeps them, and rules here name only the ones it knows of.
    let git_internal = path.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|name| name == ".git" || name.ends_with(".git"))
    });
    let project_file = path
        .components()
        .any(|part| part.as_os_str() == PROJECT_FILE);
    let guarded = git_internal
        || project_file
        || !path.is_absolute()
        || roots().any(|root| path.starts_with(root))
        || rules.write_denied_entries.iter().any(|entry| entry == path)
        || holds(path);
    if guarded {
        return None;
    }
    // The folder, so that the lock and temporary files written beside a path are
    // covered too, unless it holds something. A folder holding `.git` or the
    // project file is never granted whole: the rerun may only write the exact
    // path that was refused.
    let folder = path.parent().filter(|folder| !holds(folder));
    let folder = folder.filter(|folder| !holds_git_or_project(folder));
    folder.unwrap_or(path).to_str().map(str::to_owned)
}

fn holds_git_or_project(folder: &Path) -> bool {
    [".git", PROJECT_FILE]
        .iter()
        .any(|name| std::fs::symlink_metadata(folder.join(name)).is_ok())
}

fn host(policy: &NetworkPolicy, target: &str) -> Option<String> {
    let rule = HostPort::parse(target)?;
    let port = rule.port?;
    // A tunnel request names what it likes, a pattern included.
    let refused_anyway = rule.host.starts_with("*.")
        || policy.has_hostname_deny()
        || policy
            .deny
            .iter()
            .any(|deny| deny.matches(&rule.host, port));
    (!refused_anyway).then(|| rule.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_agent_sdk::{HostPort, NetworkMode};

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

    /// Write access to a folder is also the right to rename it, and a protected
    /// path inside it goes along to a name no rule matches.
    #[test]
    fn a_folder_that_holds_a_protection_is_never_granted() {
        let mut fixture = Fixture::new(NetworkMode::Off);
        fixture
            .protected
            .push(PathBuf::from("/srv/app/secrets.json"));

        // The folder holds a protection, or a writable root: only the path.
        for path in ["/srv/app/x", "/private/x"] {
            assert_eq!(
                fixture.grant(&[("file-write-create", path)]),
                write(&[path]),
                "{path}"
            );
        }
        // The path itself holds one: nothing.
        for path in ["/srv/app", "/srv", "/home/me", "/", "/private"] {
            assert_eq!(
                fixture.grant(&[("file-write-create", path)]),
                None,
                "{path}"
            );
        }
    }

    #[test]
    fn git_internals_are_never_offered_wherever_they_sit() {
        let fixture = Fixture::new(NetworkMode::Off);

        for path in [
            "/srv/repo/.git/worktrees/other/gitdir",
            "/srv/store/project.git/hooks/pre-commit",
            "/srv/repo/.git",
        ] {
            assert_eq!(
                fixture.grant(&[("file-write-create", path)]),
                None,
                "{path}"
            );
        }
        assert!(
            fixture
                .grant(&[("file-write-create", "/srv/repo/src/a.rs")])
                .is_some()
        );
    }

    #[test]
    fn shared_temp_is_never_offered_as_a_grant() {
        let fixture = Fixture::new(NetworkMode::Off);
        let system = std::env::temp_dir();
        for path in [
            "/tmp/servo-501/dispatcher.sock".to_owned(),
            "/private/tmp/servo-501/dispatcher.sock".to_owned(),
            "/tmp".to_owned(),
            system
                .join("servo-501/dispatcher.sock")
                .to_string_lossy()
                .into_owned(),
        ] {
            assert_eq!(
                fixture.grant(&[("file-write-create", &path)]),
                None,
                "{path}"
            );
        }
    }

    #[test]
    fn a_destination_the_broker_would_refuse_anyway_is_never_offered() {
        let fixture = Fixture::new(NetworkMode::Allowlist);

        assert_eq!(fixture.grant(&[(PROXY_DENIED, "localhost:80")]), None);
        assert_eq!(
            fixture.grant(&[
                (PROXY_REFUSAL, "crates.io:443"),
                (PROXY_DENIED, "localhost:80")
            ]),
            None
        );
    }

    #[test]
    fn the_terminal_is_never_offered() {
        let fixture = Fixture::new(NetworkMode::Off);

        assert_eq!(fixture.grant(&[("file-write-data", "/dev/tty")]), None);
        assert_eq!(
            fixture.grant(&[
                ("file-write-data", "/dev/tty"),
                ("file-write-create", "/opt/out/a")
            ]),
            write(&["/opt/out"])
        );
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
            vec![("file-write-data", "/home/me/.ssh")],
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
    fn a_network_off_refusal_never_offers_an_open_network() {
        let fixture = Fixture::new(NetworkMode::Off);

        for (operation, target) in [
            ("network-outbound", "/private/var/run/mDNSResponder"),
            ("network-outbound", "remote:*:443"),
            ("network-bind", "local:*:8080"),
            ("network-outbound", "/private/var/run/docker.sock"),
        ] {
            assert_eq!(fixture.grant(&[(operation, target)]), None, "{target}");
        }
        assert_eq!(
            fixture.grant(&[
                ("network-outbound", "remote:*:443"),
                ("file-write-create", "/opt/out/a"),
            ]),
            None
        );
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
            fixture.grant(&[(PROXY_REFUSAL, "*.com:443")]),
            None,
            "a destination is one host, never a pattern"
        );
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
    #[test]
    fn a_folder_holding_git_or_the_project_file_grants_only_the_path() {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp");
        std::fs::create_dir_all(&parent).expect("fixture parent");
        let parent = std::fs::canonicalize(parent).expect("fixture parent canonical");
        let base = parent.join(format!(
            "servo-grant-project-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let git_repo = base.join("git-repo");
        let project_repo = base.join("project-repo");
        let plain = base.join("plain");
        for folder in [&git_repo, &project_repo, &plain] {
            std::fs::create_dir_all(folder).expect("fixture folder");
        }
        std::fs::create_dir_all(git_repo.join(".git")).expect("git marker");
        std::fs::write(project_repo.join(PROJECT_FILE), "{}").expect("project marker");
        let fixture = Fixture::new(NetworkMode::Off);

        for folder in [&git_repo, &project_repo] {
            let target = folder.join("out.txt");
            let target = target.to_str().expect("utf-8 path");
            assert_eq!(
                fixture.grant(&[("file-write-create", target)]),
                write(&[target]),
                "{target}"
            );
        }
        let target = plain.join("out.txt");
        let target = target.to_str().expect("utf-8 path");
        let folder = plain.to_str().expect("utf-8 path");
        assert_eq!(
            fixture.grant(&[("file-write-create", target)]),
            write(&[folder])
        );
        assert_eq!(
            fixture.grant(&[(
                "file-write-create",
                git_repo.join(".git/config").to_str().expect("path")
            )]),
            None
        );
        assert_eq!(
            fixture.grant(&[(
                "file-write-create",
                project_repo.join(PROJECT_FILE).to_str().expect("path")
            )]),
            None
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_write_under_the_servo_home_is_never_offered() {
        let denials: Vec<Denial> = vec![
            Denial::new("file-write-create", "/home/me/.servo/trust.json"),
            Denial::new("file-write-create", "/home/me/.servo/plugins/x/state"),
        ];
        assert_eq!(
            narrow_grant(
                &Rules {
                    writable: &[PathBuf::from("/work")],
                    protected: &[],
                    write_denied: &[PathBuf::from("/home/me/.servo")],
                    write_denied_entries: &[PathBuf::from("/home/me/.servo")],
                    home: Some(Path::new("/home/me")),
                    policy: &NetworkPolicy::default(),
                },
                &denials,
            ),
            None
        );
    }
}

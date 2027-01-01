use super::*;
use servo_agent_plugin_sdk::{HostPort, NetworkMode};

struct Fixture {
    writable: Vec<PathBuf>,
    protected: Vec<PathBuf>,
    entries: Vec<PathBuf>,
    read_deny: Vec<PathBuf>,
    policy: NetworkPolicy,
}

impl Fixture {
    fn new(mode: NetworkMode) -> Self {
        Self {
            writable: vec![PathBuf::from("/work"), PathBuf::from("/private/tmp")],
            protected: vec![PathBuf::from("/home/me/.ssh")],
            entries: vec![PathBuf::from("/home/me")],
            read_deny: vec![PathBuf::from("/opt/keys/private")],
            policy: NetworkPolicy::default().with_mode(mode),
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
                read_deny: &self.read_deny,
                home: Some(Path::new("/home/me")),
                caches: &Caches {
                    own: None,
                    cargo: Some(PathBuf::from("/home/me/.cargo")),
                },
                policy: &self.policy,
            },
            &denials,
        )
    }
}

fn write(paths: &[&str]) -> Option<Capabilities> {
    Some(Capabilities::new(
        paths.iter().map(|path| (*path).to_owned()).collect(),
        None,
    ))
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
fn a_write_that_reaches_what_may_not_be_read_is_never_offered() {
    let fixture = Fixture::new(NetworkMode::Off);

    for (operation, target) in [
        ("file-write-create", "/opt/keys/private/a.lock"),
        ("file-write-data", "/opt/keys/private"),
        ("file-write-unlink", "/opt/keys/private/a"),
        ("file-write-unlink", "/opt/keys/private"),
        ("file-write-unlink", "/opt/keys"),
    ] {
        assert_eq!(
            fixture.grant(&[(operation, target)]),
            None,
            "{operation} {target}"
        );
    }
    // What is beside it is ordinary.
    for operation in ["file-write-create", "file-write-unlink"] {
        assert_eq!(
            fixture.grant(&[(operation, "/opt/keys/open")]),
            write(&["/opt/keys"]),
            "{operation}"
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
        // A copy of the folder that holds one.
        vec![("file-clone", "/home/me")],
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
        Some(Capabilities::new(
            Vec::new(),
            Some(NetworkGrant::Hosts(vec![
                "crates.io:443".to_owned(),
                "[::1]:8080".to_owned()
            ])),
        ))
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
    let project_repos = PROJECT_FILES.map(|name| base.join(name.trim_matches('.')));
    let plain = base.join("plain");
    let editor = base.join("editor/.zed");
    let cursor = base.join("cursor/.cursor");
    for folder in project_repos
        .iter()
        .chain([&git_repo, &plain, &editor, &cursor])
    {
        std::fs::create_dir_all(folder).expect("fixture folder");
    }
    std::fs::create_dir_all(git_repo.join(".git")).expect("git marker");
    for (folder, name) in project_repos.iter().zip(PROJECT_FILES) {
        let marker = folder.join(name);
        std::fs::create_dir_all(marker.parent().expect("a folder")).expect("marker folder");
        std::fs::write(marker, "{}").expect("project marker");
    }
    let fixture = Fixture::new(NetworkMode::Off);

    for folder in project_repos.iter().chain([&git_repo, &editor, &cursor]) {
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
    for (folder, name) in project_repos.iter().zip(PROJECT_FILES) {
        let file = folder.join(name);
        let file = file.to_str().expect("path");
        assert_eq!(fixture.grant(&[("file-write-create", file)]), None);
    }
    let servers = cursor.join("mcp.json");
    let servers = servers.to_str().expect("path");
    assert_eq!(fixture.grant(&[("file-write-create", servers)]), None);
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
                read_deny: &[],
                home: Some(Path::new("/home/me")),
                caches: &Caches::default(),
                policy: &NetworkPolicy::default(),
            },
            &denials,
        ),
        None
    );
}

#[test]
fn a_build_that_fetches_crates_is_asked_about_once() {
    let fixture = Fixture::new(NetworkMode::Open);
    let needs = write(&["/home/me/.cargo/registry", "/home/me/.cargo/.package-cache"]);

    let index = ("file-write-create", "/home/me/.cargo/registry/index/a/b");
    let source = ("file-write-create", "/home/me/.cargo/registry/src/a/b");
    assert_eq!(fixture.grant(&[index]), needs);
    assert_eq!(fixture.grant(&[index, source]), needs);

    let program = ("file-write-create", "/home/me/.cargo/bin/a");
    assert_eq!(fixture.grant(&[program]), write(&["/home/me/.cargo/bin"]));
    let clone = ("file-write-create", "/home/me/.cargo/git/db/a/HEAD");
    assert_eq!(fixture.grant(&[index, clone]), None);
}

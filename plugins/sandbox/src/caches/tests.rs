use super::*;
use servo_agent_sdk::NetworkPolicy;

fn context(home: &Path, mode: NetworkMode) -> ExecutorContext {
    ExecutorContext::new(
        home.join("work"),
        Some(home.to_owned()),
        Some(home.join(".servo")),
        None,
        std::env::temp_dir(),
    )
    .with_policy(NetworkPolicy::default().with_mode(mode))
}

fn caches(context: &ExecutorContext) -> Caches {
    Caches::new(context, context.servo_home.as_deref())
}

#[test]
fn caches_are_open_only_where_something_can_be_fetched_and_written() {
    let home = tempfile::tempdir().expect("home");
    let home = normalized(home.path());
    std::fs::create_dir_all(home.join(".cargo")).expect("cargo");
    let open = caches(&context(&home, NetworkMode::Open));
    let folders: Vec<_> = open.folders().cloned().collect();
    assert_eq!(
        folders,
        [
            home.join(".servo/package-cache"),
            home.join(".cargo/registry"),
            home.join(".cargo/git"),
        ]
    );
    assert!(open.cargo.contains(&home.join(".cargo/.package-cache")));
    assert!(!open.cargo.contains(&home.join(".cargo")));

    for closed in [
        context(&home, NetworkMode::Off),
        context(&home, NetworkMode::Allowlist),
        context(&home, NetworkMode::Open).with_read_only(true),
        context(&home, NetworkMode::Open).with_reads(ReadScope::Only(Vec::new())),
    ] {
        assert_eq!(caches(&closed).folders().count(), 0, "{closed:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_a_cache_is_not_opened() {
    let home = tempfile::tempdir().expect("home");
    let home = normalized(home.path());
    std::fs::create_dir_all(home.join(".cargo")).expect("cargo");
    std::fs::create_dir_all(home.join("private")).expect("private");
    let link = |to: &str, at: &str| {
        std::os::unix::fs::symlink(home.join(to), home.join(at)).expect("link");
    };
    link("private", ".cargo/registry");
    link("not-there", ".cargo/git");
    link("private/file", ".cargo/.package-cache");
    let open = caches(&context(&home, NetworkMode::Open));
    let own = home.join(".servo/package-cache");
    assert_eq!(open.folders().collect::<Vec<_>>(), [&own]);
    assert!(!open.cargo.contains(&home.join(".cargo/.package-cache")));
}

#[test]
fn each_tool_is_pointed_at_a_folder_of_its_own_whatever_the_owner_set() {
    let home = tempfile::tempdir().expect("home");
    let home = normalized(home.path());
    let mut open = caches(&context(&home, NetworkMode::Open));
    open.make();
    let own = home.join(".servo/package-cache");
    assert!(own.is_dir());
    let mut env = vec![
        ("GOCACHE".to_owned(), "/elsewhere".to_owned()),
        ("PATH".to_owned(), "/bin".to_owned()),
    ];
    open.name_in(&mut env);
    let value = |name: &str| {
        let mut named = env.iter().filter(|(key, _)| key == name);
        let value = named.next().map(|(_, value)| PathBuf::from(value));
        assert!(named.next().is_none(), "{name} twice");
        value
    };
    assert_eq!(value("PATH"), Some("/bin".into()));
    assert_eq!(value("GOCACHE"), Some(own.join("go-build")));
    assert_eq!(value("npm_config_cache"), Some(own.join("npm")));
}

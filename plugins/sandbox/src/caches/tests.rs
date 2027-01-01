use super::*;
use servo_agent_plugin_sdk::NetworkPolicy;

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
fn the_folder_is_open_only_where_something_can_be_fetched_and_written() {
    let home = tempfile::tempdir().expect("home");
    let home = normalized(home.path());
    let open = caches(&context(&home, NetworkMode::Open));
    assert_eq!(open.own, Some(home.join(".servo/package-cache")));
    for closed in [
        context(&home, NetworkMode::Off),
        context(&home, NetworkMode::Allowlist),
        context(&home, NetworkMode::Open).with_read_only(true),
        context(&home, NetworkMode::Open).with_reads(ReadScope::Only(Vec::new())),
    ] {
        assert_eq!(caches(&closed).own, None, "{closed:?}");
    }
}

#[test]
fn fetching_a_crate_needs_its_folder_and_the_lock_and_nothing_else_of_cargo() {
    let home = tempfile::tempdir().expect("home");
    let home = normalized(home.path());
    let caches = caches(&context(&home, NetworkMode::Open));
    let cargo = home.join(".cargo");
    let needs = Some(Some([cargo.join("registry"), cargo.join(".package-cache")]));
    for fetched in [
        "registry",
        "registry/index/crates",
        "registry/cache/crates/a.crate",
    ] {
        assert_eq!(caches.for_a_crate(&cargo.join(fetched)), needs, "{fetched}");
    }
    assert_eq!(caches.for_a_crate(&cargo.join("git/db/a")), Some(None));
    for other in [
        "bin/cargo",
        "config.toml",
        "registry-of-mine/a",
        ".crates.toml",
    ] {
        assert_eq!(caches.for_a_crate(&cargo.join(other)), None, "{other}");
    }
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

use super::*;

#[test]
fn a_format_that_shows_a_signature_is_known_however_it_is_spaced() {
    for format in ["%G?", "%h%GS", "%+GK", "%-GF", "% GP", "%h %x20%GG"] {
        assert!(names_signature(format), "{format}");
    }
    for format in ["%h %an", "GPG", "100%", "%%", "%C(green)%h", ""] {
        assert!(!names_signature(format), "{format}");
    }
}

#[test]
fn a_setting_is_read_with_where_it_comes_from() {
    let setting = |origin: &str, key: &str, value: &str| Setting {
        origin: origin.to_owned(),
        key: key.to_owned(),
        value: value.to_owned(),
    };
    assert_eq!(
        settings("file:.git/config\0a.b\nc\nd\0command line:\0e.f\0"),
        Some(vec![
            setting("file:.git/config", "a.b", "c\nd"),
            setting("command line:", "e.f", "true"),
        ])
    );
    assert_eq!(settings(""), Some(Vec::new()));
    assert_eq!(settings("file:x\0"), None);
}

#[cfg(unix)]
#[test]
fn a_git_that_takes_too_long_says_nothing() {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = tempfile::tempdir().expect("a directory");
    let git = folder.path().join("git");
    std::fs::write(&git, "#!/bin/sh\nexec sleep 30\n").expect("a program");
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).expect("runnable");
    let started = Instant::now();
    assert_eq!(
        configured(&git, folder.path(), Duration::from_millis(100)),
        None
    );
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn the_hardened_environment_numbers_each_setting() {
    let variables = hardened_git_env();
    let value = |name: &str| {
        variables
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(value("GIT_CONFIG_COUNT"), Some("4"));
    assert_eq!(value("GIT_CONFIG_KEY_0"), Some("core.fsmonitor"));
    assert_eq!(value("GIT_CONFIG_VALUE_1"), Some("/dev/null"));
    assert_eq!(value("GIT_OPTIONAL_LOCKS"), Some("0"));
}

#[test]
fn only_what_the_sandbox_closes_counts_as_the_own_configuration() {
    let own = OwnFiles {
        checkout: PathBuf::from("/work"),
        elsewhere: Some(PathBuf::from("/main/.git/worktrees/one")),
    };
    for file in [
        "/work/.git/config",
        "/work/.git/modules/a/config",
        "/main/.git/worktrees/one/config.worktree",
    ] {
        assert!(own.holds(Path::new(file)), "{file}");
    }
    for file in [
        "/work/tools/x.git/sub/config",
        "/work/config",
        "/main/.git/worktrees/one/sub/config",
    ] {
        assert!(!own.holds(Path::new(file)), "{file}");
    }
}

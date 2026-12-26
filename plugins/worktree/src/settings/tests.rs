use super::*;

fn read(settings: serde_json::Value) -> Result<Settings> {
    let serde_json::Value::Object(map) = settings else {
        panic!("settings are an object");
    };
    Settings::read(&PluginConfig::new(map))
}

#[test]
fn nothing_configured_means_the_default_root_and_auto_off() {
    let settings = read(serde_json::json!({})).unwrap();
    assert_eq!(settings, Settings::default());
    assert_eq!(
        settings
            .root_dir(Some(Path::new("/home/me")), Path::new("/home/me/.servo"))
            .unwrap(),
        PathBuf::from("/home/me/.servo/worktrees")
    );
}

/// `0` is how recording is turned off.
#[test]
fn how_many_turns_are_kept_is_read() {
    assert_eq!(Settings::default().snapshots, 100);
    for most in [0, 5] {
        let settings = read(serde_json::json!({ "snapshots": most })).unwrap();
        assert_eq!(settings.snapshots, most);
    }
    assert!(read(serde_json::json!({"snapshots": -1})).is_err());
}

#[test]
fn an_absolute_root_and_auto_are_read() {
    let settings = read(serde_json::json!({"root": "/srv/trees", "auto": true})).unwrap();
    assert!(settings.auto);
    assert_eq!(
        settings.root_dir(None, Path::new("/s")).unwrap(),
        PathBuf::from("/srv/trees")
    );
}

#[test]
fn a_root_under_the_home_is_expanded() {
    let settings = read(serde_json::json!({"root": "~/trees"})).unwrap();
    assert_eq!(
        settings
            .root_dir(Some(Path::new("/home/me")), Path::new("/s"))
            .unwrap(),
        PathBuf::from("/home/me/trees")
    );
}

#[test]
fn a_root_under_the_home_without_a_home_is_refused() {
    let settings = read(serde_json::json!({"root": "~/trees"})).unwrap();
    let error = settings.root_dir(None, Path::new("/s")).unwrap_err();
    assert!(error.to_string().contains("no home directory"), "{error}");
}

#[test]
fn a_relative_or_empty_root_is_refused_naming_the_key() {
    for root in ["trees", "", "~", "~me/trees", "./trees"] {
        let error = read(serde_json::json!({ "root": root })).unwrap_err();
        assert!(
            error.to_string().contains("worktree.root"),
            "{root}: {error}"
        );
    }
}

#[test]
fn an_unknown_key_or_a_wrong_type_is_refused() {
    assert!(read(serde_json::json!({"worktree_root": "/x"})).is_err());
    assert!(read(serde_json::json!({"auto": "yes"})).is_err());
}

#[cfg(test)]
mod default_prefix_tests {
    use super::*;

    #[test]
    fn nothing_configured_means_the_default_prefix_is_agents() {
        let settings = Settings::default();
        assert_eq!(settings.default_prefix, "agents");
    }

    #[test]
    fn a_custom_prefix_is_read() {
        let map = serde_json::json!({"default_prefix": "ci"});
        let serde_json::Value::Object(map) = map else {
            panic!("an object");
        };
        let settings = Settings::read(&PluginConfig::new(map)).unwrap();
        assert_eq!(settings.default_prefix, "ci");
    }

    #[test]
    fn an_empty_prefix_turns_it_off_without_being_refused() {
        let map = serde_json::json!({"default_prefix": ""});
        let serde_json::Value::Object(map) = map else {
            panic!("an object");
        };
        let settings = Settings::read(&PluginConfig::new(map)).unwrap();
        assert_eq!(settings.default_prefix, "");
    }

    #[test]
    fn an_invalid_prefix_is_refused_naming_the_key() {
        for prefix in ["Agents", "agents/ci", "-x", "a b"] {
            let map = serde_json::json!({ "default_prefix": prefix });
            let serde_json::Value::Object(map) = map else {
                panic!("an object");
            };
            let error = Settings::read(&PluginConfig::new(map)).unwrap_err();
            assert!(
                error.to_string().contains("worktree.default_prefix"),
                "{prefix}: {error}"
            );
        }
    }
}

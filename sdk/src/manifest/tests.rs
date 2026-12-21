use super::*;

#[test]
fn a_new_manifest_targets_this_api() {
    let manifest = Manifest::new("jobs", "0.0.0", "background jobs");
    assert_eq!(manifest.api_version, API_VERSION);
    assert_eq!(manifest.priority, 0, "the default orders nothing");
}

#[test]
fn api_compatibility_accepts_the_supported_range_and_names_each_mismatch() {
    assert_eq!(negotiate_api_version(MIN_API_VERSION), Ok(()));
    assert_eq!(negotiate_api_version(API_VERSION), Ok(()));

    let old = negotiate_api_version(MIN_API_VERSION - 1).unwrap_err();
    assert_eq!(
        old,
        ApiVersionError::PluginTooOld {
            plugin: MIN_API_VERSION - 1,
            min: MIN_API_VERSION,
        }
    );
    assert!(old.problem("jobs").contains("requires at least"));
    assert!(old.hint().contains("rebuild the plugin"));

    let new = negotiate_api_version(API_VERSION + 1).unwrap_err();
    assert_eq!(
        new,
        ApiVersionError::PluginTooNew {
            plugin: API_VERSION + 1,
            host: API_VERSION,
        }
    );
    assert!(new.problem("jobs").contains("newer than this servo"));
    assert!(new.hint().contains("upgrade servo"));
    assert_eq!(new.plugin(), API_VERSION + 1);
}

#[test]
fn every_manifest_this_crate_builds_is_compatible() {
    let manifest = Manifest::new("jobs", "0.0.0", "background jobs");
    assert_eq!(manifest.compatibility(), Ok(()));
}

#[test]
fn a_manifest_declares_no_hook_timeout_unless_asked_to() {
    let plain = Manifest::new("jobs", "0.0.0", "background jobs");
    assert_eq!(plain.hook_timeout_s, None, "the host default applies");

    let slow = plain.with_hook_timeout_s(120);
    assert_eq!(slow.hook_timeout_s, Some(120));
    assert_eq!(slow.id, "jobs", "the rest is untouched");
}

#[test]
fn a_manifest_declares_no_narrowing_unless_asked_to() {
    let plain = Manifest::new("jobs", "0.0.0", "background jobs");
    assert!(plain.narrow.is_empty());
    const RULES: &[NarrowRule] = &[NarrowRule::limit("limits.requests")];
    let narrowed = plain.with_narrow(RULES);
    assert!(std::ptr::eq(narrowed.narrow, RULES));
    assert_eq!(narrowed.narrow[0].key, "limits.requests");
    assert_eq!(narrowed.narrow[0].check, NarrowCheck::Limit);
    assert_eq!(
        NarrowRule::default_on("guard").check,
        NarrowCheck::DefaultOn
    );
}

#[test]
fn ids_are_lower_case_config_keys() {
    for good in [
        "core",
        "jobs",
        "context_files",
        "a1",
        "abcdefghijklmnopqrstuvwxyz_12345",
    ] {
        assert!(Manifest::is_valid_id(good), "{good} should be usable");
    }
    for bad in [
        "",
        "a",
        "Core",
        "agents-md",
        "_jobs",
        "1jobs",
        "jobs_",
        "jobs__md",
        "jobs md",
        "abcdefghijklmnopqrstuvwxyz_123456",
    ] {
        assert!(!Manifest::is_valid_id(bad), "{bad} should be refused");
    }
}

#[test]
fn the_longest_valid_id_is_thirty_two_characters() {
    assert!(Manifest::is_valid_id(&"a".repeat(32)));
    assert!(!Manifest::is_valid_id(&"a".repeat(33)));
}

#[test]
fn display_names_the_version_with_the_id() {
    assert_eq!(Manifest::new("core", "1.2.3", "").to_string(), "core 1.2.3");
}

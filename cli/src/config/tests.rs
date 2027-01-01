use super::*;
use serde_json::json;
use servo_agent_plugin_sdk::{PluginApply, PluginListing};
use std::cell::RefCell;
use std::fs;

/// A home whose user config holds `text`, and the sources that read it.
fn home(text: Option<&str>) -> (tempfile::TempDir, Sources, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("home/config.json");
    if let Some(text) = text {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
    }
    let sources = Sources::new(dir.path()).with_user_config(&path);
    (dir, sources, path)
}

fn no_toggle(_: &str, _: bool) -> Result<PluginToggle, Fail> {
    panic!("only a plugin's `disabled` key is a toggle")
}

fn toggled(id: &str, changed: bool, apply: PluginApply) -> PluginToggle {
    PluginToggle::new(
        PluginListing::new(id.to_owned(), "1", "").with_enabled(true),
        apply,
    )
    .with_config_path(Some("/home/config.json".to_owned()))
    .with_changed(changed)
}

#[test]
fn get_reads_a_set_key_and_tells_unset_from_unknown() {
    let (_dir, sources, _) = home(Some(
        r#"{"tui": {"bash_verbosity": "output"}, "compaction": {"auto": true}}"#,
    ));
    assert_eq!(
        get(&sources, "tui.bash_verbosity").unwrap(),
        Some(json!("output"))
    );
    assert_eq!(
        get(&sources, "tui").unwrap(),
        Some(json!({"bash_verbosity": "output"}))
    );
    assert_eq!(get(&sources, "compaction.auto").unwrap(), Some(json!(true)));
    assert_eq!(get(&sources, "tui.transcript_verbosity").unwrap(), None);
    assert_eq!(
        get(&sources, "compaction.auto_threshold_percent").unwrap(),
        None
    );
    let typo = get(&sources, "tui.bash_verbosty").unwrap_err();
    assert!(
        typo.to_string().contains("not a key this build reads"),
        "{typo}"
    );
    let stranger = get(&sources, "nosuch.key").unwrap_err();
    assert!(
        stranger
            .message()
            .contains("neither a config key nor a plugin"),
        "{}",
        stranger.message()
    );
    assert!(
        stranger.message().contains("compaction"),
        "{}",
        stranger.message()
    );
    let malformed = get(&sources, "a..b").unwrap_err();
    assert!(
        malformed.to_string().contains("empty key segment"),
        "{malformed}"
    );
}

#[test]
fn entries_list_every_leaf_with_a_dotted_id_quoted() {
    let (_dir, sources, _) = home(Some(
        r#"{"providers": {"o": {"models": {"gpt-4.1": {"context_window": 9}}}}, "bash": {}}"#,
    ));
    let listed = entries(&sources).unwrap();
    assert_eq!(
        listed,
        vec![
            ConfigEntry::new("bash", json!({})),
            ConfigEntry::new(
                r#"providers.o.models."gpt-4.1".context_window"#.to_owned(),
                json!(9)
            ),
        ]
    );
    assert!(table(&listed).contains("KEY"));
    let (_dir, missing, _) = home(None);
    assert!(entries(&missing).unwrap().is_empty());
}

#[test]
fn set_writes_the_value_keeping_the_file_and_says_when_it_applies() {
    let (_dir, sources, path) = home(Some("{\n  // mine\n}\n"));
    let change = set(&sources, "tui.bash_verbosity", "output", no_toggle).unwrap();
    assert_eq!(change.key, "tui.bash_verbosity");
    assert!(change.changed);
    assert_eq!(change.apply, ConfigApply::NextSession);
    assert_eq!(
        change.config_path.as_deref(),
        Some(path.display().to_string().as_str())
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("// mine"), "{text}");
    assert_eq!(
        get(&sources, "tui.bash_verbosity").unwrap(),
        Some(json!("output"))
    );
    let again = set(&sources, "tui.bash_verbosity", "output", no_toggle).unwrap();
    assert!(!again.changed);
    let number = set(&sources, "bash.default_timeout_s", "30", no_toggle).unwrap();
    assert_eq!(number.apply, ConfigApply::Reload);
    assert_eq!(
        get(&sources, "bash.default_timeout_s").unwrap(),
        Some(json!(30))
    );
}

#[test]
fn session_auto_title_sets_gets_and_unsets_for_the_next_session() {
    let (_dir, sources, path) = home(Some("{}"));
    let set_change = set(&sources, "session.auto_title", "false", no_toggle).unwrap();
    assert!(set_change.changed);
    assert_eq!(set_change.apply, ConfigApply::NextSession);
    assert_eq!(
        get(&sources, "session.auto_title").unwrap(),
        Some(json!(false))
    );
    let unset_change = unset(&sources, "session.auto_title", no_toggle).unwrap();
    assert!(unset_change.changed);
    assert_eq!(unset_change.apply, ConfigApply::NextSession);
    assert_eq!(get(&sources, "session.auto_title").unwrap(), None);
    assert!(!fs::read_to_string(&path).unwrap().contains("auto_title"));
}

#[test]
fn set_creates_a_missing_file() {
    let (_dir, sources, path) = home(None);
    set(
        &sources,
        "telemetry.otlp.endpoint",
        "http://localhost:4317",
        no_toggle,
    )
    .unwrap();
    assert!(path.exists());
    assert_eq!(
        set(
            &sources,
            "telemetry.otlp.include_content",
            "true",
            no_toggle
        )
        .unwrap()
        .apply,
        ConfigApply::NextSession
    );
}

#[test]
fn a_refused_value_leaves_the_file_and_says_nothing_was_written() {
    let (_dir, sources, path) = home(Some("{ \"bash\": {} }\n"));
    for (key, value, problem) in [
        ("bash.default_timeout_s", "soon", "whole number"),
        ("tui.bash_verbosity", "loud", "tui.bash_verbosity"),
        ("compaction.auto_threshold_percent", "101", "compaction"),
        ("tui.bash_verbosty", "output", "not a key this build reads"),
        ("nosuch.key", "1", "neither a config key nor a plugin"),
    ] {
        let fail = set(&sources, key, value, no_toggle).unwrap_err();
        assert!(
            fail.message().contains(problem),
            "{key}: {}",
            fail.message()
        );
    }
    let fail = set(&sources, "bash.default_timeout_s", "soon", no_toggle).unwrap_err();
    assert!(
        fail.message().contains("nothing was written"),
        "{}",
        fail.message()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"bash\": {} }\n");
}

#[test]
fn a_plugin_switch_goes_through_the_plugin_toggle() {
    let (_dir, sources, path) = home(Some("{}"));
    let asked = RefCell::new(Vec::new());
    let toggle = |id: &str, enabled: bool| {
        asked.borrow_mut().push((id.to_owned(), enabled));
        Ok(toggled(id, true, PluginApply::NextSession))
    };
    let off = set(&sources, "compaction.disabled", "true", toggle).unwrap();
    assert_eq!(off.apply, ConfigApply::NextSession);
    assert_eq!(off.key, "compaction.disabled");
    set(&sources, "compaction.disabled", "false", |id, enabled| {
        toggle(id, enabled)
    })
    .unwrap();
    unset(&sources, "compaction.disabled", |id, enabled| {
        toggle(id, enabled)
    })
    .unwrap();
    assert_eq!(
        asked.into_inner(),
        vec![
            ("compaction".to_owned(), false),
            ("compaction".to_owned(), true),
            ("compaction".to_owned(), true),
        ]
    );
    let not_bool = set(&sources, "compaction.disabled", "yes", no_toggle).unwrap_err();
    assert!(
        not_bool.message().contains("takes true or false"),
        "{}",
        not_bool.message()
    );
    let refused = set(&sources, "core.disabled", "true", |_, _| {
        Err(Fail::new("the core plugin cannot be disabled", "leave it"))
    })
    .unwrap_err();
    assert!(refused.message().contains("cannot be disabled"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "{}");
}

#[test]
fn a_write_that_disables_the_secret_store_a_provider_reads_its_key_from_is_refused() {
    // `mock` names no key variable, so its key is the keychain secret.
    let (_dir, sources, path) = home(Some(
        r#"{"model": {"default": "mock/m"}, "providers": {"mock": {"base_url": "http://x"}}}"#,
    ));
    let before = fs::read_to_string(&path).unwrap();
    let fail = set(&sources, "secrets", r#"{"disabled": true}"#, no_toggle).unwrap_err();
    assert!(
        fail.message().contains("provider mock reads its key from"),
        "{}",
        fail.message()
    );
    assert!(
        fail.message().contains("nothing was written"),
        "{}",
        fail.message()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    // With the key in a variable, nothing depends on the store.
    let (_dir, sources, _) = home(Some(
        r#"{"model": {"default": "mock/m"}, "providers": {"mock": {"base_url": "http://x", "api_key_env": "K"}}}"#,
    ));
    set(&sources, "secrets", r#"{"disabled": true}"#, no_toggle).unwrap();
}

#[test]
fn unset_removes_a_key_and_leaves_an_absent_one_alone() {
    let (_dir, sources, path) = home(Some(
        "{ \"tui\": { \"bash_verbosity\": \"output\" } } // end\n",
    ));
    let removed = unset(&sources, "tui.bash_verbosity", no_toggle).unwrap();
    assert!(removed.changed);
    assert_eq!(removed.apply, ConfigApply::NextSession);
    assert!(fs::read_to_string(&path).unwrap().contains("// end"));
    let absent = unset(&sources, "tui.bash_verbosity", no_toggle).unwrap();
    assert!(!absent.changed);
    let typo = unset(&sources, "tui.bash_verbosty", no_toggle).unwrap_err();
    assert!(
        typo.to_string().contains("not a key this build reads"),
        "{typo}"
    );
}

#[test]
fn unset_removes_a_key_this_build_no_longer_reads() {
    let (_dir, sources, _) = home(Some(r#"{"tui": {"commands": "output"}}"#));
    let removed = unset(&sources, "tui.commands", no_toggle).unwrap();
    assert!(removed.changed);
    assert_eq!(entries(&sources).unwrap()[0].value, json!({}));
}

#[test]
fn a_change_reports_what_it_did_and_when_it_applies() {
    let change = |changed| {
        ConfigChange::new("bash.default_timeout_s", ConfigApply::Reload)
            .with_config_path(Some("/h/config.json".to_owned()))
            .with_changed(changed)
    };
    assert_eq!(
        report(&change(true), true),
        "Set bash.default_timeout_s in /h/config.json\nApplies: after /reload\n"
    );
    assert_eq!(
        report(&change(false), true),
        "bash.default_timeout_s already holds that value in /h/config.json\n"
    );
    assert_eq!(
        report(&change(true), false),
        "Removed bash.default_timeout_s in /h/config.json\nApplies: after /reload\n"
    );
    assert_eq!(
        report(&change(false), false),
        "bash.default_timeout_s was not set in /h/config.json\n"
    );
    assert_eq!(plain(&json!("text")), "text");
    assert_eq!(plain(&json!(["a", 1])), r#"["a",1]"#);
}

#[test]
fn the_editor_is_visual_then_editor_skipping_empty_ones() {
    let env = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<String, String>>()
    };
    assert_eq!(
        editor(&env(&[("VISUAL", "code --wait"), ("EDITOR", "vi")])).as_deref(),
        Some("code --wait")
    );
    assert_eq!(
        editor(&env(&[("VISUAL", " "), ("EDITOR", "vi")])).as_deref(),
        Some("vi")
    );
    assert_eq!(editor(&env(&[])), None);
    assert_eq!(
        draft_path(Path::new("/h/config.json")),
        PathBuf::from(format!("/h/config.edit-{}.json", std::process::id()))
    );
}

#[cfg(unix)]
#[test]
fn an_edit_that_validates_is_written_and_reported_per_key() {
    let (dir, sources, path) = home(Some(
        "{\n  \"tui\": { \"bash_verbosity\": \"output\" }\n}\n",
    ));
    let replacement = dir.path().join("good.json");
    fs::write(
            &replacement,
            "{\n  // edited\n  \"bash\": { \"default_timeout_s\": 9 },\n  \"trust\": { \"deny_behavior\": \"no_config\" }\n}\n",
        )
        .unwrap();
    let said = edit(&sources, &format!("cp {}", replacement.display())).unwrap();
    assert!(said.starts_with("Wrote "), "{said}");
    assert!(
        said.contains("Applies: after /reload (bash.default_timeout_s)"),
        "{said}"
    );
    assert!(
        said.contains("Applies: next session (tui.bash_verbosity)"),
        "{said}"
    );
    assert!(
        said.contains("Applies: restart (trust.deny_behavior)"),
        "{said}"
    );
    assert!(fs::read_to_string(&path).unwrap().contains("// edited"));
    assert!(!draft_path(&path).exists());
}

#[cfg(unix)]
#[test]
fn an_edit_left_alone_or_abandoned_changes_nothing() {
    let (_dir, sources, path) = home(Some("{}\n"));
    assert!(edit(&sources, "true").unwrap().starts_with("No changes"));
    let quit = edit(&sources, "false").unwrap_err();
    assert!(
        quit.message().contains("exited with status 1"),
        "{}",
        quit.message()
    );
    assert!(
        quit.message().contains("was not changed"),
        "{}",
        quit.message()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "{}\n");
    assert!(!draft_path(&path).exists());
    let (_dir, missing, missing_path) = home(None);
    assert!(edit(&missing, "true").unwrap().starts_with("No changes"));
    assert!(!missing_path.exists());
}

#[cfg(unix)]
#[test]
fn an_edit_that_does_not_validate_keeps_the_draft() {
    let (_dir, sources, path) = home(Some("{ broken\n"));
    let fail = edit(&sources, "printf '{\"tui\": {\"bash_verbosity\": 5}}' >").unwrap_err();
    let draft = draft_path(&path);
    assert!(
        fail.message().contains("your edit is kept in"),
        "{}",
        fail.message()
    );
    assert!(
        fail.message().contains(&draft.display().to_string()),
        "{}",
        fail.message()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ broken\n");
    assert!(draft.exists());
    // A broken config can still be fixed through the editor.
    let fixed = edit(
        &sources,
        "printf '{\"tui\": {\"bash_verbosity\": \"output\"}}' >",
    )
    .unwrap();
    assert!(
        fixed.contains("Applies: next session (tui.bash_verbosity)"),
        "{fixed}"
    );
}

#[cfg(unix)]
#[test]
fn an_edit_is_refused_when_the_config_changed_meanwhile() {
    let (_dir, sources, path) = home(Some("{}\n"));
    let editor = format!(
        "printf '{{\"a\": 1}}' > {}; printf '{{\"bash\": {{}}}}' >",
        path.display()
    );
    let fail = edit(&sources, &editor).unwrap_err();
    assert!(
        fail.message().contains("changed while it was being edited"),
        "{}",
        fail.message()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"a\": 1}");
    assert!(draft_path(&path).exists());
    let none = edit(&Sources::new(path.parent().unwrap()), "true").unwrap_err();
    assert!(
        none.message().contains("no user config file"),
        "{}",
        none.message()
    );
    let unstartable = edit(&sources, "/no/such/editor").unwrap_err();
    assert!(
        unstartable.message().contains("exited with status 127"),
        "{}",
        unstartable.message()
    );
}

#[test]
fn the_editor_starts_a_new_file_as_the_other_writers_do() {
    let (_dir, sources, path) = home(None);
    let key = servo_agent_core::parse_config_key("theme").expect("a key");
    servo_agent_core::set_user_config_key_if::<servo_agent_core::ConfigError>(
        &sources,
        &key,
        &json!("light"),
        |_| Ok(()),
    )
    .expect("the file is created");

    let written = fs::read_to_string(path).expect("created");
    let start = NEW_CONFIG_FILE.trim_end_matches("\n}\n");
    assert!(written.starts_with(start), "{written}");
    let seed: Value = serde_json::from_str(NEW_CONFIG_FILE).expect("JSON");
    let published = servo_agent_core::config_json_schema(&[]);
    assert_eq!(seed, json!({ "$schema": published["$id"] }));
}

#[test]
fn a_resolved_listing_names_each_source_and_what_waits_for_trust() {
    let (dir, sources, path) = home(Some(r#"{"tui": {"bash_verbosity": "output"}}"#));
    fs::create_dir_all(dir.path().join(".git")).unwrap();
    let project = dir.path().join(".servo.json");
    fs::write(&project, r#"{"secrets": {}}"#).unwrap();
    let sources = sources
        .with_env("SERVO_HOME", &dir.path().join("home").to_string_lossy())
        .with_project_config(servo_agent_core::ProjectConfigPolicy::SkipUntrusted);

    let (settings, skipped) = resolved(&sources).unwrap();
    assert_eq!(skipped.len(), 1);
    let rows: Vec<Value> = settings.iter().map(resolved_json).collect();
    let row = |key: &str| {
        rows.iter()
            .find(|row| row["key"] == key)
            .unwrap_or_else(|| panic!("{key} is listed: {rows:?}"))
    };
    let set = row("tui.bash_verbosity");
    assert_eq!(set["value"], "output");
    assert_eq!(set["source"], path.display().to_string());
    assert_eq!(set["waits_for_trust"], false);
    let waiting = row("secrets");
    assert_eq!(waiting["waits_for_trust"], true);

    let table = resolved_table(&settings);
    assert!(table.starts_with("KEY"), "{table}");
    assert!(table.contains("(waits for trust)"), "{table}");
    let about: Vec<&ResolvedSetting> = settings.iter().collect();
    let lines = sources_of(&about);
    assert_eq!(lines[0], format!("Set by {}", path.display()));
    assert!(lines[1].starts_with("Waits for trust: "), "{lines:?}");
}

#[test]
fn every_setting_says_what_it_does_and_a_broken_project_does_not_hide_them() {
    let (dir, sources, user) = home(Some(r#"{"voice": {"record": "hold"}}"#));
    let all = settings(&sources).unwrap();
    let find = |key: &str| all.iter().find(|setting| setting.key == key).unwrap();
    for setting in &all {
        assert!(!setting.about.is_empty(), "{}", setting.key);
    }
    let record = find("voice.record");
    assert_eq!(record.set, Some(json!("hold")));
    assert_eq!(record.default, Some(json!("toggle")));
    assert_eq!(record.overridden, None);
    assert!(all.iter().all(|setting| setting.key != "voice.disabled"));

    fs::write(dir.path().join(".servo.json"), "{").unwrap();
    assert_eq!(settings(&sources).unwrap().len(), all.len());
    fs::write(user, "{").unwrap();
    assert!(settings(&sources).is_err(), "the person's own file is read");
}

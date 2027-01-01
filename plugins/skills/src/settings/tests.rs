use serde_json::json;
use servo_agent_plugin_sdk::HostContext;

use super::*;

fn config(settings: serde_json::Value, host: HostContext) -> PluginConfig {
    PluginConfig::new(settings.as_object().cloned().unwrap()).with_host(host)
}

fn host() -> HostContext {
    HostContext::new()
        .with_cwd("/repo/sub")
        .with_project("/repo", true)
        .with_home("/home/u")
        .with_servo_home("/srv/servo")
}

#[test]
fn the_defaults_search_servo_first_then_the_other_tools() {
    let dirs = Dirs::resolve(&config(json!({}), host())).unwrap();
    let global: Vec<&str> = dirs.global.iter().map(|d| d.to_str().unwrap()).collect();
    assert_eq!(
        global,
        [
            "/srv/servo/skills",
            "/home/u/.agents/skills",
            "/home/u/.claude/skills",
            "/home/u/.pi/skills",
            "/home/u/.codex/skills",
            "/home/u/.gemini/skills",
            "/home/u/.github/skills",
            "/home/u/.copilot/skills",
            "/home/u/.cursor/skills",
        ]
    );
    let project: Vec<&str> = dirs.project.iter().map(|d| d.to_str().unwrap()).collect();
    assert_eq!(project.len(), 9);
    assert_eq!(project[0], "/repo/.servo/skills");
    assert_eq!(project[1], "/repo/.agents/skills");
    assert_eq!(project[8], "/repo/.cursor/skills");
    assert_eq!(dirs.project_root.as_deref(), Some(Path::new("/repo")));
    assert!(dirs.project_trusted);
    assert!(dirs.warnings.is_empty());
}

#[test]
fn a_host_with_no_locations_searches_nowhere() {
    let dirs = Dirs::resolve(&config(json!({}), HostContext::new())).unwrap();
    assert!(dirs.global.is_empty());
    assert!(dirs.project.is_empty());
    assert!(!dirs.project_trusted, "nothing is trusted by default");
}

#[test]
fn a_configured_list_replaces_the_default() {
    let settings = json!({
        "global_dirs": ["~/team-skills", "/opt/skills"],
        "project_dirs": ["tools/skills", "./more"],
    });
    let dirs = Dirs::resolve(&config(settings, host())).unwrap();
    assert_eq!(
        dirs.global,
        [
            PathBuf::from("/home/u/team-skills"),
            PathBuf::from("/opt/skills")
        ]
    );
    assert_eq!(
        dirs.project,
        [
            PathBuf::from("/repo/tools/skills"),
            PathBuf::from("/repo/./more")
        ]
    );
}

#[test]
fn an_empty_list_turns_its_scope_off() {
    let settings = json!({ "global_dirs": [], "project_dirs": [] });
    let dirs = Dirs::resolve(&config(settings, host())).unwrap();
    assert!(dirs.global.is_empty());
    assert!(dirs.project.is_empty());
}

#[test]
fn a_global_entry_must_be_absolute_or_under_home() {
    let error = Dirs::resolve(&config(json!({ "global_dirs": ["skills"] }), host())).unwrap_err();
    let said = error.to_string();
    assert!(said.contains("global_dirs entry skills"), "{said}");
    assert!(said.contains("absolute path or start with ~/"), "{said}");
}

#[test]
fn a_bare_tilde_slash_names_no_directory() {
    let error = Dirs::resolve(&config(json!({ "global_dirs": ["~/"] }), host())).unwrap_err();
    assert!(error.to_string().contains("names no directory"), "{error}");
}

#[test]
fn a_home_entry_without_a_home_is_skipped_and_said() {
    let settings = json!({ "global_dirs": ["~/skills", "/opt/skills"] });
    let dirs = Dirs::resolve(&config(settings, HostContext::new())).unwrap();
    assert_eq!(dirs.global, [PathBuf::from("/opt/skills")]);
    assert_eq!(dirs.warnings.len(), 1);
    assert!(dirs.warnings[0].contains("~/skills"), "{:?}", dirs.warnings);
}

#[test]
fn a_project_entry_cannot_leave_the_project() {
    for entry in ["../skills", "a/../../b", "/etc/skills", "", "  "] {
        let settings = json!({ "project_dirs": [entry] });
        let error = Dirs::resolve(&config(settings, host())).unwrap_err();
        assert!(
            error.to_string().contains("project_dirs entry"),
            "{entry:?}: {error}"
        );
    }
}

#[test]
fn an_unknown_key_is_refused() {
    let error = Dirs::resolve(&config(json!({ "dirs": [] }), host())).unwrap_err();
    assert!(error.to_string().contains("dirs"), "{error}");
}

#[test]
fn a_list_of_the_wrong_type_is_refused() {
    let error = Dirs::resolve(&config(json!({ "global_dirs": "~/x" }), host())).unwrap_err();
    assert!(error.to_string().contains("plugin settings"), "{error}");
}

#[test]
fn an_untrusted_project_is_still_located() {
    let host = HostContext::new().with_project("/repo", false);
    let dirs = Dirs::resolve(&config(json!({}), host)).unwrap();
    assert!(!dirs.project_trusted);
    assert_eq!(dirs.project.len(), 9, "so its skills can be counted");
}

#[test]
fn entries_that_need_a_home_share_a_warning() {
    let said = |entries: &[&str]| {
        let entries: Vec<String> = entries.iter().map(|it| (*it).to_owned()).collect();
        without_home(&entries)
    };
    assert_eq!(said(&[]), None);
    let why = "skipped: this session has no home directory to resolve ~/ against";
    let one = format!("skills.global_dirs entry ~/a was {why}");
    assert_eq!(said(&["~/a"]), Some(one));
    let two = format!("skills.global_dirs entries ~/a and ~/b were {why}");
    assert_eq!(said(&["~/a", "~/b"]), Some(two));
}

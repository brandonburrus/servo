use serde_json::json;

use super::*;

/// What becomes of the one hook of `event`, with `fields` on top of a line for `bash`.
fn one(event: &str, fields: Value) -> Result<Hook, String> {
    let mut hook = json!({ "bash": "x" });
    let into = hook.as_object_mut().unwrap();
    for (key, value) in fields.as_object().unwrap() {
        into.insert(key.clone(), value.clone());
    }
    into.retain(|_, value| !value.is_null());
    let mut contents = all(&json!({ "version": 1, "hooks": { event: [hook] } }));
    match contents.hooks.pop() {
        Some(hook) => Ok(hook),
        None => Err(contents.skipped.remove(0).why),
    }
}

fn all(file: &Value) -> Contents {
    let mut contents = Contents::new("p".to_owned(), Format::Copilot);
    add(&mut contents, file.as_object().unwrap());
    contents
}

fn line(hook: &Hook) -> &str {
    match &hook.program {
        PackageProgram::Shell(line) => line,
        PackageProgram::Direct { program, .. } => program,
    }
}

#[test]
fn the_name_of_an_event_chooses_how_a_hook_is_told() {
    use PackageEvent::*;
    for (own, shared, event) in [
        ("sessionStart", "SessionStart", SessionStart),
        ("userPromptSubmitted", "UserPromptSubmit", UserPromptSubmit),
        ("preToolUse", "PreToolUse", PreToolUse),
        ("postToolUse", "PostToolUse", PostToolUse),
        (
            "postToolUseFailure",
            "PostToolUseFailure",
            PostToolUseFailure,
        ),
        ("agentStop", "Stop", Stop),
    ] {
        for (name, dialect) in [
            (own, PackageDialect::Copilot),
            (shared, PackageDialect::CopilotCompatible),
        ] {
            let hook = one(name, json!({})).unwrap();
            assert_eq!((hook.event, hook.dialect), (event, dialect), "{name}");
        }
    }
    let why = one("sessionEnd", json!({})).unwrap_err();
    assert_eq!(why, "Servo does not have that event");
}

#[test]
fn a_matcher_has_all_of_the_name() {
    for (matcher, own, shared) in [
        ("", true, true),
        ("*", true, true),
        ("bash", true, true),
        ("bash|edit", true, true),
        ("ask_user|ba.*", true, true),
        ("Bash", false, true),
        ("Edit|Bash", false, true),
        ("ba", false, false),
        ("Edit|Write", false, false),
        ("(", false, false),
    ] {
        let fires = |event: &str| one(event, json!({ "matcher": matcher })).is_ok();
        assert_eq!(fires("preToolUse"), own, "{matcher}");
        assert_eq!(fires("PreToolUse"), shared, "{matcher}");
        assert!(fires("agentStop"), "it has none");
    }
}

#[test]
fn the_line_for_this_system_runs() {
    let here = LINES[0];
    let hook = one("preToolUse", json!({ here: "here", "command": "any" })).unwrap();
    assert_eq!(line(&hook), "here");
    let any = json!({ "bash": null, "command": "any", "powershell": "y" });
    assert_eq!(line(&one("preToolUse", any).unwrap()), "any");
    let direct = json!({ "bash": null, "exec": "node", "args": ["a b"] });
    let direct = one("preToolUse", direct).unwrap();
    let args = vec!["a b".to_owned()];
    let program = "node".to_owned();
    assert_eq!(direct.program, PackageProgram::Direct { program, args });
    for (fields, why) in [
        (json!({ "bash": null, "powershell": "x" }), "another system"),
        (json!({ "bash": null }), "no command"),
        (json!({ "exec": "node" }), "both an exec"),
        (json!({ "type": "http", "url": "https://a.b" }), "type http"),
        (json!({ "type": "prompt", "prompt": "hi" }), "type prompt"),
    ] {
        let said = one("preToolUse", fields).unwrap_err();
        assert!(said.contains(why), "{said}");
    }
}

#[test]
fn it_sets_what_it_names_and_nothing_of_the_owner() {
    let hook = json!({
        "env": { "A": "${PLUGIN_ROOT}/a", "B": "b" }, "cwd": "${COPILOT_PLUGIN_ROOT}/hooks",
        "timeoutSec": 5, "timeout": 9,
    });
    let hook = one("preToolUse", hook).unwrap();
    let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    assert_eq!(hook.env, [pair("A", "${PLUGIN_ROOT}/a"), pair("B", "b")]);
    assert_eq!(hook.folder.as_deref(), Some("hooks"));
    assert_eq!(hook.timeout_s, 5);
    let alias = one("preToolUse", json!({ "timeout": 9, "cwd": "." })).unwrap();
    assert_eq!((alias.timeout_s, alias.folder.as_deref()), (9, Some("")));
    assert_eq!(one("preToolUse", json!({})).unwrap().timeout_s, TIMEOUT);
    for value in ["${TOKEN}", "$TOKEN", "${PLUGIN_ROOT}/$TOKEN", "${TOKEN:-x}"] {
        let why = one("preToolUse", json!({ "env": { "A": value } })).unwrap_err();
        assert!(why.contains("its A needs a variable"), "{value}: {why}");
    }
    for cwd in ["..", "/tmp", "${CLAUDE_PROJECT_DIR}", "${PLUGIN_ROOT}/../x"] {
        let why = one("preToolUse", json!({ "cwd": cwd })).unwrap_err();
        assert_eq!(why, "it starts outside the plugin", "{cwd}");
    }
}

#[test]
fn a_file_can_group_its_hooks_or_turn_them_off() {
    let grouped = json!({ "hooks": { "PreToolUse": [{ "matcher": "Bash", "hooks": [
        { "type": "command", "command": "a" }, { "command": "b" },
    ] }] } });
    let grouped = all(&grouped);
    let lines: Vec<&str> = grouped.hooks.iter().map(line).collect();
    assert_eq!(lines, ["a", "b"]);
    let off = json!({ "disableAllHooks": true, "hooks": { "preToolUse": [{ "bash": "x" }] } });
    let newer = json!({ "version": 2, "hooks": { "preToolUse": [{ "bash": "x" }] } });
    for file in [off, newer] {
        let contents = all(&file);
        assert!(contents.hooks.is_empty());
        assert_eq!(contents.skipped[0].what, "the hooks");
    }
}

#[test]
fn what_it_sets_is_a_part_of_what_is_approved() {
    let definition = |fields: Value| one("preToolUse", fields).unwrap().definition();
    let plain = definition(json!({}));
    assert_ne!(plain, definition(json!({ "env": { "A": "b" } })));
    assert_ne!(plain, definition(json!({ "cwd": "hooks" })));
    let shared = one("PreToolUse", json!({})).unwrap().definition();
    assert_ne!(plain, shared);
}

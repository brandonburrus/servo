use serde_json::json;

use super::*;

/// What becomes of the one hook of `event` with `matcher` and the fields of `handler`.
fn read(event: &str, matcher: &str, handler: Value) -> Result<Hook, String> {
    let mut contents = Contents::new("p".to_owned(), super::super::contents::Format::Claude);
    let mut hook = json!({ "type": "command", "command": "x" });
    let fields = hook.as_object_mut().unwrap();
    for (key, value) in handler.as_object().unwrap() {
        fields.insert(key.clone(), value.clone());
    }
    let file = json!({ event: [{ "matcher": matcher, "hooks": [hook] }] });
    add_claude(&mut contents, file.as_object().unwrap());
    match contents.hooks.pop() {
        Some(hook) => Ok(hook),
        None => Err(contents.skipped.remove(0).why),
    }
}

#[test]
fn a_matcher_is_a_list_of_names_or_a_pattern() {
    for (matcher, fires) in [
        ("", true),
        ("*", true),
        ("Bash", true),
        ("Write|Bash", true),
        ("Edit, Bash", true),
        ("Ba.*", true),
        (".*", true),
        ("^(Bash|Write)$", true),
        ("Bas", false),
        ("bash", false),
        ("Edit|Write", false),
        ("mcp__.*", false),
        ("(", false),
    ] {
        let hook = read("PreToolUse", matcher, json!({}));
        assert_eq!(hook.is_ok(), fires, "{matcher}: {hook:?}");
    }
    for event in ["UserPromptSubmit", "Stop"] {
        assert!(read(event, "Write", json!({})).is_ok(), "{event} has none");
    }
}

#[test]
fn a_session_starts_or_goes_on() {
    let starts = |matcher: &str| read("SessionStart", matcher, json!({})).map(|hook| hook.starts);
    assert_eq!(starts("").unwrap(), [""; 0]);
    assert_eq!(starts("startup|resume|clear").unwrap(), [""; 0]);
    assert_eq!(starts("startup|clear|compact").unwrap(), ["startup"]);
    assert!(starts("compact").unwrap_err().contains("would never run"));
}

#[test]
fn an_if_narrows_the_commands() {
    let only =
        |event: &str, rule: &str| read(event, "", json!({ "if": rule })).map(|hook| hook.only);
    let git = Some("git push *".to_owned());
    assert_eq!(only("PreToolUse", "Bash(git push *)").unwrap(), git);
    assert_eq!(only("PostToolUse", "Bash").unwrap(), None);
    assert_eq!(only("PostToolUse", "Bash(*)").unwrap(), None);
    assert!(
        only("PreToolUse", "Edit(*.ts)")
            .unwrap_err()
            .contains("never run")
    );
    assert!(
        only("PreToolUse", "Bash(git")
            .unwrap_err()
            .contains("cannot read")
    );
    assert!(
        only("Stop", "Bash(git *)")
            .unwrap_err()
            .contains("never runs")
    );
}

#[test]
fn the_fields_say_how_it_runs() {
    let hook = read("PreToolUse", "", json!({})).unwrap();
    assert_eq!(hook.program, PackageProgram::Shell("x".to_owned()));
    assert_eq!((hook.timeout_s, hook.in_background), (600, false));
    let prompt = read("UserPromptSubmit", "", json!({})).unwrap();
    assert_eq!(prompt.timeout_s, 30);
    for (given, timeout) in [(json!(0.2), 1), (json!(7), 7), (json!(9000), 600)] {
        let hook = read("Stop", "", json!({ "timeout": given })).unwrap();
        assert_eq!(hook.timeout_s, timeout);
    }
    let hook = read("Stop", "", json!({ "args": ["a"], "async": true })).unwrap();
    let args = vec!["a".to_owned()];
    let program = "x".to_owned();
    assert_eq!(hook.program, PackageProgram::Direct { program, args });
    assert!(hook.in_background);
    for (fields, why) in [
        (json!({ "type": "http" }), "of the type http"),
        (json!({ "type": 1 }), "no type"),
        (json!({ "command": " " }), "no command"),
        (json!({ "args": "a" }), "args"),
        (json!({ "shell": "powershell" }), "bash alone"),
        (json!({ "command": "x ${user_config.key}" }), "a setting"),
        (json!({ "timeout": "1" }), "timeout"),
        (json!({ "timeout": -1 }), "timeout"),
    ] {
        let refused = read("Stop", "", fields.clone()).unwrap_err();
        assert!(refused.contains(why), "{fields}: {refused}");
    }
}

#[test]
fn a_hook_that_never_runs_is_named_before_the_rest() {
    let mut contents = Contents::new("p".to_owned(), super::super::contents::Format::Claude);
    let hook = json!({ "type": "command", "command": "x", "onFailure": "block" });
    let file = json!({ "hooks": {
        "SessionEnd": [{ "hooks": [hook] }],
        "PreToolUse": [{ "matcher": "Bash" }, { "matcher": "Write", "hooks": [hook, hook] }],
        "Stop": [{ "hooks": [hook] }],
    } });
    add_claude(&mut contents, file.as_object().unwrap());
    let skipped: Vec<&str> = contents.skipped.iter().map(|it| it.what.as_str()).collect();
    assert_eq!(skipped[0], "the PreToolUse hook for Write");
    assert!(skipped.contains(&"the SessionEnd hooks"));
    assert!(skipped.contains(&"the PreToolUse hook for Bash"));
    assert!(skipped.contains(&"onFailure of a Stop hook"));
    assert_eq!(contents.hooks.len(), 1);
}

#[test]
fn the_standard_takes_its_own_fields_alone() {
    let read = |event: &str, handlers: Value| {
        let mut contents = Contents::new("p".to_owned(), super::super::contents::Format::Standard);
        let file = json!({ event: handlers });
        let check = |command: &str| match command {
            "gone" => Err("it is gone".to_owned()),
            _ => Ok(()),
        };
        add_standard(&mut contents, file.as_object().unwrap(), &check);
        match contents.hooks.pop() {
            Some(hook) => Ok(hook),
            None => Err(contents.skipped.remove(0).why),
        }
    };
    let hook = read(
        "Stop",
        json!([{ "command": "x", "args": ["a"], "extensions": { "e": {} } }]),
    );
    let hook = hook.unwrap();
    assert_eq!((hook.timeout_s, hook.starts.len()), (60, 0));
    for (event, handlers) in [
        ("PostToolUseFailure", json!([{ "command": "x" }])),
        ("Stop", json!([])),
        ("Stop", json!([{ "command": "gone" }])),
        ("Stop", json!([{ "command": "" }])),
        ("Stop", json!([{ "command": "x", "timeout": 3 }])),
        (
            "Stop",
            json!([{ "command": "x", "extensions": { "e": 1 } }]),
        ),
        ("Stop", json!(["x"])),
    ] {
        assert!(read(event, handlers.clone()).is_err(), "{event} {handlers}");
    }
}

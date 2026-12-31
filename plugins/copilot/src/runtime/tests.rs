use std::os::unix::fs::PermissionsExt as _;

use super::*;

fn program(folder: &Path, script: &str) -> PathBuf {
    let path = folder.join("copilot");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).expect("writes");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("sets");
    path
}

#[test]
fn the_program_is_the_named_one_or_the_first_that_no_command_could_write() {
    let folder = tempfile::tempdir().expect("a folder");
    let (work, good) = (folder.path().join("work"), folder.path().join("good"));
    for folder in [&work, &good] {
        std::fs::create_dir(folder).expect("made");
    }
    let (its_own, there) = (program(&work, "exit 0"), program(&good, "exit 0"));
    let path = [Path::new("relative"), Path::new("/nowhere"), &work, &good];
    let path = std::env::join_paths(path).expect("a path");
    assert_eq!(find_program(None, &path, &work), Ok(there.clone()));
    let named = Some(there.clone().into_os_string());
    assert_eq!(find_program(named, OsStr::new(""), &work), Ok(there));
    assert!(matches!(
        find_program(Some("copilot".into()), &path, &work),
        Err(Error::Invalid(_))
    ));
    let missing = |path: &OsStr| match find_program(None, path, &work) {
        Err(Error::Secret { problem, hint }) => (problem, hint),
        found => panic!("{found:?}"),
    };
    assert!(missing(OsStr::new("bin:")).1.contains("copilot login"));
    let (problem, hint) = missing(work.as_os_str());
    assert!(
        problem.contains(&*its_own.display().to_string()),
        "{problem}"
    );
    assert!(hint.contains("outside the project"), "{hint}");
}

#[test]
fn a_token_is_named_and_never_written_on_the_command_line() {
    assert_eq!(
        arguments(false),
        ["--server", "--stdio", "--no-auto-update"]
    );
    assert!(arguments(true).ends_with(&["--auth-token-env", TOKEN_VARIABLE, "--no-auto-login"]));
}

#[test]
fn a_list_keeps_what_can_be_used_and_adds_fusion() {
    let models = listed(&json!({ "models": [
        {
            "id": "claude-opus-5.6",
            "capabilities": {
                "limits": { "max_context_window_tokens": 200_000, "max_output_tokens": 64_000 },
                "supports": { "vision": true, "reasoningEffort": true },
            },
            "supportedReasoningEfforts": ["low", "high"],
            "policy": { "state": "enabled" },
        },
        { "id": "off", "policy": { "state": "disabled" } },
        { "id": "plain", "capabilities": { "supports": { "reasoningEffort": false } } },
    ] }));
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["claude-opus-5.6", "plain", "fusion"]);
    assert_eq!(models[0].context_window, Some(200_000));
    assert_eq!(models[0].image_input, Some(true));
    assert_eq!(models[0].efforts.as_ref().map(Vec::len), Some(2));
    assert_eq!(models[1].efforts, Some(Vec::new()));
    let tiers: Vec<String> = models[2]
        .efforts
        .iter()
        .flatten()
        .map(ToString::to_string)
        .collect();
    assert_eq!(tiers, TIERS);

    let named = listed(&json!({ "models": [{ "id": "fusion" }] }));
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].efforts.as_ref().map(Vec::len), Some(3));
    assert!(listed(&json!({})).is_empty());
}

#[test]
fn the_program_gets_what_it_needs_of_the_environment_and_no_other_keys() {
    for name in [
        "PATH",
        "HOME",
        "GH_TOKEN",
        "COPILOT_HOME",
        "https_proxy",
        "XDG_CONFIG_HOME",
    ] {
        assert!(is_handed_on(name), "{name}");
    }
    for name in [
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "SERVO_TOKEN",
        "AWS_SECRET_ACCESS_KEY",
    ] {
        assert!(!is_handed_on(name), "{name}");
    }
}

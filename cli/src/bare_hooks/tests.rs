use std::sync::Arc;

use serde_json::json;
use servo_agent_plugin_sdk::{Redaction, Redactor};

use super::*;

/// Puts stars in place of what it is told is a secret.
struct Stars;

impl Redactor for Stars {
    fn id(&self) -> &str {
        "stars"
    }

    fn redact(&self, text: &str, known: &[String]) -> Redaction {
        let scrub = |text: String, known: &String| text.replace(known, "***");
        Redaction::new(known.iter().fold(text.to_owned(), scrub), 1)
    }
}

/// The hooks of a config with one `worktree_remove` command for each of `scripts`.
pub(crate) fn configured(scripts: &[&str]) -> BareHooks {
    let handlers: Vec<_> = scripts
        .iter()
        .map(|script| {
            json!({"event": "worktree_remove", "type": "command", "command": "/bin/sh",
                "args": ["-c", script]})
        })
        .collect();
    let settings = json!({ "handlers": handlers });
    let config =
        servo_agent_plugin_sdk::PluginConfig::new(settings.as_object().expect("a map").clone());
    hooks_of(&config, Box::new(|_| Ok(Bare::unconfined())))
}

fn hooks_of(config: &servo_agent_plugin_sdk::PluginConfig, confines: Confines) -> BareHooks {
    let mut registry = servo_agent_plugin_sdk::Registry::new("hooks");
    block_on(servo_agent_plugin_hooks::plugin().register(&mut registry, config))
        .expect("registers");
    BareHooks {
        hooks: registry.into_contributions().hooks().to_vec(),
        timeouts: BTreeMap::new(),
        redaction: RedactionBoundary::new(Some(Arc::new(Stars)), None)
            .with_seeds(["hunter22-hunter22"]),
        confines,
    }
}

fn asked(scripts: &[&str]) -> (Said, Vec<String>) {
    let mut faults = Vec::new();
    let removal = Removal {
        path: Path::new("/trees/fix"),
        branch: None,
        root: None,
        cwd: Path::new("/repo"),
    };
    let said = configured(scripts).may_remove(removal, &mut faults);
    (said, faults)
}

#[test]
fn a_removal_goes_on_unless_a_hook_is_against_it() {
    assert_eq!(asked(&[]), (Said::Go, vec![]));
    assert_eq!(asked(&["exit 0"]), (Said::Go, vec![]));
    let quiet = Said::Blocked("it gave no reason".to_owned());
    assert_eq!(asked(&["exit 2"]), (quiet, vec![]));
    let (said, _) = asked(&["echo hunter22-hunter22 is there >&2; exit 2"]);
    assert_eq!(said, Said::Blocked("*** is there".to_owned()));
}

#[test]
fn a_hook_that_fails_is_named_and_the_others_are_asked() {
    let (said, faults) = asked(&["exit 1", "echo no >&2; exit 2"]);
    assert_eq!(said, Said::Blocked("no".to_owned()));
    assert!(
        matches!(&faults[..], [one] if one.contains("worktree_remove hook command#0 failed")),
        "{faults:?}"
    );
}

#[test]
fn a_projects_hook_is_asked_only_in_what_confines_it() {
    use servo_agent_plugin_sdk::{ConfigScope, HostContext, PluginConfig, SettingsLayer};

    let dir = tempfile::tempdir().expect("a folder");
    let handler = json!({"handlers": [{
        "event": "worktree_remove", "type": "command", "command": "/bin/sh",
        "args": ["-c", "touch ran; echo in use >&2; exit 2"]
    }]});
    let layer = SettingsLayer::new(
        ConfigScope::Project,
        "/repo/.servo.json",
        handler.as_object().expect("a map").clone(),
    );
    let config = PluginConfig::new(serde_json::Map::new())
        .with_extension(vec![layer])
        .with_host(HostContext::new().with_project("/repo", true));
    let ask = |confines| {
        let removal = Removal {
            path: Path::new("/trees/fix"),
            branch: None,
            root: None,
            cwd: dir.path(),
        };
        let mut faults = Vec::new();
        let said = hooks_of(&config, confines).may_remove(removal, &mut faults);
        (said, faults)
    };

    let (said, faults) = ask(Box::new(|_| Err(Fail::new("no sandbox here", "none"))));
    assert_eq!(said, Said::Go);
    assert_eq!(faults.len(), 2, "{faults:?}");
    assert_eq!(faults[0], "no sandbox here");
    assert!(faults[1].contains("nothing to run"), "{faults:?}");
    assert!(!dir.path().join("ran").exists());

    let (said, faults) = ask(Box::new(|_| Ok(Bare::unconfined())));
    assert_eq!((said, faults), (Said::Blocked("in use".to_owned()), vec![]));
}

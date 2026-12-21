//! `servo sandbox status`: what would confine a session, without starting one.

use std::path::PathBuf;

use serde_json::{Value, json};
use servo_agent_core::{SandboxSetup, Sources, load_sandbox_config};
use servo_agent_sdk::SandboxPosture;

use crate::args::Fail;
use crate::out::Out;
use crate::plugins;

const SCHEMA_VERSION: u32 = 1;

pub(crate) fn status(json_output: bool) -> Result<u8, Fail> {
    let sources = Sources::from_process().map_err(|error| {
        Fail::new(
            format!("the config could not be read: {error}"),
            "check the user and project config files",
        )
    })?;
    // The source stays in the line: a problem in a file, `$SERVO_*`, or `-c`
    // has to say which, or the reader cannot find what to fix.
    let setup: SandboxSetup = load_sandbox_config(&sources).map_err(crate::app::fail_from)?;
    let set = servo_agent_core::PluginSet::load(
        &plugins::builtins(),
        &setup.plugins,
        plugins::REQUIRED,
        "servo",
    )
    .map_err(|error| Fail::new(error.problem().to_owned(), error.hint().to_owned()))?;
    let servo_home = sources
        .servo_home()
        .map(|home| crate::sessions::absolute_home(&home))
        .transpose()
        .map_err(|error| {
            Fail::new(
                format!("the servo home directory could not be resolved: {error}"),
                "set SERVO_HOME to a directory servo may write to",
            )
        })?;
    let user_home = crate::app::user_home(&sources.env);
    let user_config = sources
        .user_config
        .as_ref()
        .map(|path| crate::sessions::absolute_home(path))
        .transpose()
        .map_err(|error| {
            Fail::new(
                format!("the user config path could not be resolved: {error}"),
                "set SERVO_CONFIG to a path servo may read",
            )
        })?;
    let mode = setup.sandbox.mode.clone();
    let paths = StatusPaths {
        servo_home,
        user_home,
        user_config,
        cwd: sources.cwd.clone(),
    };
    let report = describe(&mode, &setup, &set, &paths);
    drop(set);
    let mut out = Out::stdout();
    if json_output {
        let value = report.json();
        out.line(serde_json::to_string_pretty(&value).map_err(|error| {
            Fail::new(
                format!("the sandbox report could not be serialized: {error}"),
                "this is a bug in servo",
            )
        })?)?;
    } else {
        out.text(report.human())?;
    }
    Ok(0)
}

struct StatusPaths {
    servo_home: Option<PathBuf>,
    user_home: Option<PathBuf>,
    user_config: Option<PathBuf>,
    cwd: PathBuf,
}

struct Report {
    configured_mode: String,
    unavailable_reason: Option<String>,
    posture: Option<SandboxPosture>,
    available_executors: Vec<String>,
    network: servo_agent_sdk::NetworkPolicy,
}

fn describe(
    mode: &str,
    setup: &SandboxSetup,
    set: &servo_agent_core::PluginSet,
    paths: &StatusPaths,
) -> Report {
    let available_executors: Vec<String> = set
        .contributions()
        .executors()
        .iter()
        .filter(|registered| registered.executor.availability().is_ok())
        .map(|registered| registered.executor.id().to_owned())
        .collect();
    let Some(registered) = set.executor(mode) else {
        return Report {
            configured_mode: mode.to_owned(),
            unavailable_reason: Some(format!("this build has no executor for `{mode}`")),
            posture: None,
            available_executors,
            network: setup.sandbox.network.clone(),
        };
    };
    if let Err(reason) = registered.executor.availability() {
        return Report {
            configured_mode: mode.to_owned(),
            unavailable_reason: Some(reason),
            posture: None,
            available_executors,
            network: setup.sandbox.network.clone(),
        };
    }
    let context = status_context(setup, paths);
    let (posture, reason) = match registered.executor.posture(&context) {
        Ok(posture) => (Some(posture), None),
        Err(error) => (
            None,
            Some(format!("the executor could not be created: {error}")),
        ),
    };
    let network = posture.as_ref().map_or_else(
        || setup.sandbox.network.clone(),
        |posture| posture.network.clone(),
    );
    Report {
        configured_mode: mode.to_owned(),
        unavailable_reason: reason,
        posture,
        available_executors,
        network,
    }
}

/// The read-only context `servo sandbox status` asks a factory about.
fn status_context(setup: &SandboxSetup, paths: &StatusPaths) -> servo_agent_sdk::ExecutorContext {
    let audit_path = paths
        .servo_home
        .as_ref()
        .map(|home| home.join("logs/network-denials.jsonl"));
    servo_agent_sdk::ExecutorContext {
        workspace: paths.cwd.clone(),
        session_dir: None,
        session_id: None,
        home: paths.user_home.clone(),
        servo_home: paths.servo_home.clone(),
        user_config: paths.user_config.clone(),
        temp_dir: std::env::temp_dir(),
        read_deny: servo_agent_sdk::resolve_read_deny(
            paths.user_home.as_deref(),
            &setup.sandbox.read_deny,
        ),
        policy: setup.sandbox.network.clone(),
        audit_path,
        audit: None,
        redactor: None,
    }
}

impl Report {
    fn json(&self) -> Value {
        let posture = self.posture.as_ref();
        json!({
            "schema_version": SCHEMA_VERSION,
            "configured_mode": self.configured_mode,
            "executor": posture.map(|posture| posture.executor.clone()),
            "available": posture.is_some(),
            "unavailable_reason": self.unavailable_reason,
            "sandboxed": posture.map(|posture| posture.sandboxed),
            "summary": posture.map(|posture| posture.summary.clone()),
            "writable_paths": posture.map(|posture| posture.writable_paths.clone()),
            "protected_paths": posture.map(|posture| posture.protected_paths.clone()),
            "network": {
                "mode": self.network.mode.as_str(),
                "allow": self.network.allow.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "deny": self.network.deny.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "effective_allow": self.network.effective_allow().iter().map(ToString::to_string).collect::<Vec<_>>(),
            },
            "egress_broker": posture.and_then(|posture| posture.egress_broker.clone()),
            "hosted_boundary_outside_containment": posture
                .map(|posture| posture.hosted_boundary_outside_containment),
            "escalation_grants": posture.map(|posture| posture.escalation_grants),
            "available_executors": self.available_executors,
        })
    }

    fn human(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("executor: {}\n", self.configured_mode));
        if let Some(reason) = &self.unavailable_reason {
            out.push_str(&format!("available: no ({reason})\n"));
        } else {
            out.push_str("available: yes\n");
        }
        out.push_str(&format!("network: {}\n", self.network.mode.as_str()));
        let effective = self.network.effective_allow();
        if !effective.is_empty() {
            out.push_str(&format!(
                "  allow: {}\n",
                effective
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if !self.network.deny.is_empty() {
            out.push_str(&format!(
                "  deny:  {}\n",
                self.network
                    .deny
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if let Some(posture) = &self.posture {
            out.push_str(&format!(
                "containment: {}\n",
                if posture.sandboxed {
                    "sandboxed"
                } else {
                    "none"
                }
            ));
            out.push_str(&format!("summary: {}\n", posture.summary));
            if !posture.writable_paths.is_empty() {
                out.push_str(&format!(
                    "writable paths: {}\n",
                    posture
                        .writable_paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if !posture.protected_paths.is_empty() {
                out.push_str(&format!(
                    "protected paths: {}\n",
                    posture
                        .protected_paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if let Some(broker) = &posture.egress_broker {
                out.push_str(&format!("egress broker: {broker}\n"));
            }
            out.push_str(&format!(
                "hosted commands outside containment: {}\n",
                if posture.hosted_boundary_outside_containment {
                    "yes"
                } else {
                    "no"
                }
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn setup(entry: &str) -> (tempfile::TempDir, Sources) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let config = dir.path().join("config.json");
        fs::write(&config, entry).expect("config written");
        let user_home = dir.path().join("user");
        fs::create_dir_all(user_home.join(".ssh")).expect("user home");
        let sources = Sources::new(dir.path().join("work"))
            .with_user_config(&config)
            .with_env("HOME", &user_home.to_string_lossy())
            .with_env("SERVO_HOME", &dir.path().join("home").to_string_lossy());
        fs::create_dir_all(&sources.cwd).expect("workspace");
        (dir, sources)
    }

    fn report(sources: &Sources) -> Report {
        let setup = load_sandbox_config(sources).expect("sandbox config loads");
        let set = servo_agent_core::PluginSet::load(
            &plugins::builtins(),
            &setup.plugins,
            plugins::REQUIRED,
            "servo",
        )
        .expect("plugins load");
        let servo_home = sources
            .servo_home()
            .map(|home| crate::sessions::absolute_home(&home))
            .transpose()
            .expect("servo home resolves");
        let user_home = crate::app::user_home(&sources.env);
        let user_config = sources
            .user_config
            .as_ref()
            .map(|path| crate::sessions::absolute_home(path))
            .transpose()
            .expect("user config resolves");
        let paths = StatusPaths {
            servo_home,
            user_home,
            user_config,
            cwd: sources.cwd.clone(),
        };
        describe(&setup.sandbox.mode, &setup, &set, &paths)
    }

    #[test]
    fn status_context_separates_the_user_home_from_the_servo_home() {
        let (_dir, sources) = setup(r#"{"sandbox": {"mode": "none"}}"#);
        let sandbox_setup = load_sandbox_config(&sources).expect("sandbox config loads");
        let servo_home = sources
            .servo_home()
            .map(|home| crate::sessions::absolute_home(&home))
            .transpose()
            .expect("servo home resolves")
            .expect("servo home");
        let user_home = crate::app::user_home(&sources.env).expect("user home");
        assert_ne!(user_home, servo_home);
        let user_config = Some(
            crate::sessions::absolute_home(&sources.user_config.clone().expect("user config"))
                .expect("absolute user config"),
        );

        let paths = StatusPaths {
            servo_home: Some(servo_home.clone()),
            user_home: Some(user_home.clone()),
            user_config: user_config.clone(),
            cwd: sources.cwd.clone(),
        };
        let context = status_context(&sandbox_setup, &paths);

        assert_eq!(context.home, Some(user_home));
        assert_eq!(context.servo_home, Some(servo_home.clone()));
        assert_eq!(context.user_config, user_config);
        assert_eq!(
            context.audit_path,
            Some(servo_home.join("logs/network-denials.jsonl"))
        );
        assert_eq!(context.session_dir, None);
        assert!(context.audit.is_none());
        assert!(context.redactor.is_none());
    }

    #[test]
    fn status_reports_the_network_the_none_executor_enforces() {
        let (_dir, sources) = setup(
            r#"{
                "sandbox": {
                    "mode": "none",
                    "network": {
                        "mode": "allowlist",
                        "allow": ["example.com:443", "*.trusted.test"],
                        "deny": ["blocked.test"]
                    }
                }
            }"#,
        );
        let report = report(&sources);
        let value = report.json();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["configured_mode"], "none");
        assert_eq!(value["executor"], "none");
        assert_eq!(value["available"], true);
        assert_eq!(value["sandboxed"], false);
        assert_eq!(value["network"]["mode"], "open");
        assert_eq!(value["network"]["allow"], serde_json::json!([]));
        assert_eq!(value["network"]["deny"], serde_json::json!([]));
        assert_eq!(value["network"]["effective_allow"], serde_json::json!([]));
        assert_eq!(value["hosted_boundary_outside_containment"], false);
        assert_eq!(value["escalation_grants"], 0);
        assert!(value["egress_broker"].is_null());
        assert_eq!(value["unavailable_reason"], Value::Null);
        assert!(
            value["available_executors"]
                .as_array()
                .expect("a list")
                .iter()
                .any(|id| id == "none")
        );
        let human = report.human();
        assert!(human.contains("executor: none"), "{human}");
        assert!(human.contains("available: yes"), "{human}");
        assert!(human.contains("network: open"), "{human}");
        assert!(!human.contains("  allow:"), "{human}");
        assert!(!human.contains("  deny:"), "{human}");
        assert!(human.contains("containment: none"), "{human}");
    }

    #[test]
    fn status_falls_back_to_the_configured_network_when_the_executor_is_unavailable() {
        let (_dir, sources) = setup(
            r#"{
                "sandbox": {
                    "mode": "docker",
                    "network": {
                        "mode": "allowlist",
                        "allow": ["example.com:443", "blocked.test", "*.allowed.test"],
                        "deny": ["blocked.test", "*.allowed.test"]
                    }
                }
            }"#,
        );
        let report = report(&sources);
        let value = report.json();
        assert_eq!(value["network"]["mode"], "allowlist");
        assert_eq!(
            value["network"]["allow"],
            serde_json::json!(["example.com:443", "blocked.test", "*.allowed.test"])
        );
        assert_eq!(
            value["network"]["effective_allow"],
            serde_json::json!(["example.com:443"])
        );
        let human = report.human();
        assert!(human.contains("allow: example.com:443\n"), "{human}");
        assert!(
            human.contains("deny:  blocked.test, *.allowed.test"),
            "{human}"
        );
    }

    #[test]
    fn status_reports_an_unregistered_mode_as_unavailable() {
        let (_dir, sources) =
            setup(r#"{"sandbox": {"mode": "docker", "network": {"mode": "off"}}}"#);
        let report = report(&sources);
        let value = report.json();
        assert_eq!(value["configured_mode"], "docker");
        assert_eq!(value["available"], false);
        assert_eq!(value["executor"], Value::Null);
        assert_eq!(value["sandboxed"], Value::Null);
        assert!(
            value["unavailable_reason"]
                .as_str()
                .expect("a reason")
                .contains("no executor for `docker`"),
            "{value}"
        );
        assert!(
            report.human().contains("available: no"),
            "{}",
            report.human()
        );
    }

    #[test]
    fn a_default_config_reports_the_platform_default_executor() {
        let (_dir, sources) = setup("{}");
        let report = report(&sources);
        assert_eq!(
            report.configured_mode,
            servo_agent_core::default_sandbox_mode()
        );
        let posture = report
            .posture
            .as_ref()
            .expect("the default executor is available");
        assert_eq!(posture.executor, servo_agent_core::default_sandbox_mode());
        assert_eq!(posture.sandboxed, cfg!(target_os = "macos"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_status_reports_seatbelt_and_a_status_only_broker_for_an_allowlist() {
        let (_dir, sources) = setup(
            r#"{"sandbox": {"mode": "macos", "network": {"mode": "allowlist", "allow": ["example.com"]}}}"#,
        );
        let report = report(&sources);
        let posture = report.posture.as_ref().expect("macos executor exists");
        assert_eq!(posture.executor, "macos");
        assert!(posture.sandboxed);
        assert!(posture.available);
        let workspace = std::fs::canonicalize(&sources.cwd).expect("canonical workspace");
        assert!(
            posture.writable_paths.contains(&workspace),
            "the workspace is writable: {:?}",
            posture.writable_paths
        );
        let user_home = crate::app::user_home(&sources.env).expect("user home");
        let ssh = std::fs::canonicalize(user_home.join(".ssh")).expect("canonical .ssh");
        assert!(
            posture.protected_paths.contains(&ssh),
            "protected paths should include the user's ~/.ssh: {:?}",
            posture.protected_paths
        );
        assert_eq!(
            posture.egress_broker.as_deref(),
            Some("per-session loopback"),
            "status reports the broker a session would start without starting it"
        );
        let value = report.json();
        assert_eq!(value["executor"], "macos");
        assert_eq!(value["sandboxed"], true);
        assert_eq!(value["network"]["mode"], "allowlist");
        assert_eq!(
            value["network"]["effective_allow"],
            serde_json::json!(["example.com"])
        );
        assert_eq!(value["egress_broker"], "per-session loopback");
        assert_eq!(
            value["available_executors"],
            serde_json::json!(["none", "macos"])
        );
        let human = report.human();
        assert!(human.contains("executor: macos"), "{human}");
        assert!(human.contains("containment: sandboxed"), "{human}");
        assert!(
            human.contains("egress broker: per-session loopback"),
            "{human}"
        );
        assert!(
            !human.contains("127.0.0.1:"),
            "status starts no broker: {human}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_with_network_off_starts_no_broker() {
        let (_dir, sources) =
            setup(r#"{"sandbox": {"mode": "macos", "network": {"mode": "off"}}}"#);
        let report = report(&sources);
        assert!(
            report
                .posture
                .as_ref()
                .expect("posture")
                .egress_broker
                .is_none()
        );
        assert!(report.json()["egress_broker"].is_null());
        assert!(
            !report.human().contains("egress broker:"),
            "{}",
            report.human()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_with_open_network_starts_no_broker() {
        let (_dir, sources) =
            setup(r#"{"sandbox": {"mode": "macos", "network": {"mode": "open"}}}"#);
        let report = report(&sources);
        assert!(
            report
                .posture
                .as_ref()
                .expect("posture")
                .egress_broker
                .is_none()
        );
        assert!(report.json()["egress_broker"].is_null());
    }
}

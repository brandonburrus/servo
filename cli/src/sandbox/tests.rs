use super::*;
use servo_agent_core::load_sandbox_config;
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
    let status = crate::verbs::resolve(crate::args::HelpTopic::Sandbox, "status")
        .expect("`sandbox status` is a verb");
    report_for(status, sources).expect("a report")
}

/// Records the workspace each registration was told it serves.
struct HostSpy(std::sync::Arc<std::sync::Mutex<Vec<Option<PathBuf>>>>);

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::Plugin for HostSpy {
    fn manifest(&self) -> servo_agent_plugin_sdk::Manifest {
        servo_agent_plugin_sdk::Manifest::new("host_spy", "0.0.0", "records the host")
    }

    async fn register(
        &self,
        _registry: &mut servo_agent_plugin_sdk::Registry,
        config: &servo_agent_plugin_sdk::PluginConfig,
    ) -> servo_agent_plugin_sdk::Result<()> {
        let cwd = config.host().cwd().map(ToOwned::to_owned);
        self.0.lock().expect("not poisoned").push(cwd);
        Ok(())
    }
}

/// The extra plugin is installed process-wide, which nextest's process per test
/// keeps to this one.
#[test]
fn status_registers_plugins_for_the_workspace_it_reports_on() {
    let seen = std::sync::Arc::default();
    plugins::install(
        "servo",
        vec![std::sync::Arc::new(HostSpy(std::sync::Arc::clone(&seen)))],
    );
    let (_dir, sources) = setup(r#"{"sandbox": {"mode": "none"}}"#);

    report(&sources);

    assert_eq!(
        *seen.lock().expect("not poisoned"),
        [Some(sources.cwd.clone())]
    );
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

    let paths = SandboxPaths {
        servo_home: Some(servo_home.clone()),
        user_home: Some(user_home.clone()),
        user_config: user_config.clone(),
        cwd: sources.cwd.clone(),
    };
    let context = context(&sandbox_setup.sandbox, &paths);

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
    let (_dir, sources) = setup(r#"{"sandbox": {"mode": "docker", "network": {"mode": "off"}}}"#);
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
            .contains("no executor for docker"),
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
    let (_dir, sources) = setup(r#"{"sandbox": {"mode": "macos", "network": {"mode": "off"}}}"#);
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
    let (_dir, sources) = setup(r#"{"sandbox": {"mode": "macos", "network": {"mode": "open"}}}"#);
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

#[test]
fn a_report_walks_the_project_once() {
    let checkouts = crate::checkouts::Checkouts::trusted();
    let sources = checkouts.sources(&checkouts.main());

    let (walks, _) = checkouts.walks(|| report(&sources));

    assert_eq!(walks, (1, 0));
}

/// What `script` prints in what the programs of a project run in, and how it ends.
fn ran_bare(sources: &Sources, script: &str, sensitive: &[String]) -> (String, Option<i32>) {
    use servo_agent_plugin_sdk::SpawnSpec;
    use tokio::io::AsyncReadExt;

    let sandbox = load_sandbox_config(sources).expect("loads").sandbox;
    let paths = SandboxPaths::of(sources).expect("the paths");
    let (_, _, set) =
        crate::app::load_from(sources, crate::verbs::Load::Full).expect("the plugins load");
    let bare = Bare::new(&set, &sandbox, &paths, &sources.env, sensitive).expect("is made");
    crate::blocking::block_on(async {
        let args = vec!["-c".to_owned(), script.to_owned()];
        let spec = SpawnSpec::new("/bin/sh", &sources.cwd).with_args(args);
        let mut child = bare.confinement.spawn(spec).await.expect("starts");
        let mut said = String::new();
        let mut output = child.output();
        output.read_to_string(&mut said).await.expect("is read");
        (said, child.wait().await.expect("ends").code)
    })
}

#[test]
fn a_projects_programs_get_the_environment_of_commands_outside_a_session() {
    let (_dir, sources) = setup(r#"{"sandbox": {"mode": "none", "env_allow": ["CI_*"]}}"#);
    let sources = sources
        .with_env("PATH", "/usr/bin:/bin")
        .with_env("CI_JOB", "7")
        .with_env("CI_LOGIN", "hunter22-hunter22")
        .with_env("OPENAI_API_KEY", "sk-not-for-it");
    let script =
        r#"touch "$TMPDIR/x" && echo "${CI_JOB-} ${CI_LOGIN-none} ${OPENAI_API_KEY-none}""#;

    let ran = ran_bare(&sources, script, &["hunter22-hunter22".to_owned()]);

    assert_eq!(ran, ("7 none none\n".to_owned(), Some(0)));
}

#[cfg(target_os = "macos")]
#[test]
fn macos_keeps_a_projects_programs_in_the_project_outside_a_session() {
    let (dir, sources) = setup(r#"{"sandbox": {"mode": "macos"}}"#);
    let sources = sources.with_env("PATH", "/usr/bin:/bin");
    let script = r#"echo a > "$TMPDIR/x" && echo a > inside && ! echo a > "$HOME/outside""#;

    let (said, code) = ran_bare(&sources, script, &[]);

    assert_eq!(code, Some(0), "{said}");
    assert!(dir.path().join("work/inside").exists());
    assert!(!dir.path().join("user/outside").exists());
}

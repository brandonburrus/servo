use super::*;
use servo_agent_core::{PluginDiagnosisEntry, ProjectRoot};
use servo_agent_sdk::ConfigScope;

fn passing_diagnosis() -> ConfigDiagnosis {
    ConfigDiagnosis {
        layers: vec![ConfigLayerDiagnosis {
            scope: ConfigScope::User,
            path: PathBuf::from("/tmp/config.json"),
            state: ConfigLayerState::Loaded,
            skipped_keys: Vec::new(),
        }],
        errors: Vec::new(),
        skipped: Vec::new(),
        settings: Some(ConfigDiagnosisSettings {
            plugins: BTreeMap::new(),
            providers: vec![ProviderDiagnosis {
                name: "openai".to_owned(),
                api: "chat_completions".to_owned(),
                key: Some(KeySource::Env("OPENAI_API_KEY".to_owned())),
            }],
            sandbox_mode: "macos".to_owned(),
        }),
        model: Some(ResolvedModel {
            provider: "openai".to_owned(),
            id: "gpt".to_owned(),
        }),
        roles: vec![RoleDiagnosis {
            role: "default".to_owned(),
            provider: "openai".to_owned(),
            model: "gpt".to_owned(),
            key: Some(KeySource::Env("OPENAI_API_KEY".to_owned())),
        }],
    }
}

fn plugin_diagnosis(store: Option<&str>, enabled: bool) -> PluginDiagnosis {
    PluginDiagnosis {
        plugins: vec![PluginDiagnosisEntry {
            id: "secrets".to_owned(),
            version: "1.0.0".to_owned(),
            enabled,
            issues: Vec::new(),
        }],
        errors: Vec::new(),
        warnings: Vec::new(),
        secret_store_id: store.map(str::to_owned),
    }
}

#[test]
fn config_reports_collected_errors_and_untrusted_skips() {
    let mut diagnosis = passing_diagnosis();
    assert_eq!(config_check(&diagnosis).status, Status::Pass);

    diagnosis.errors.push(ConfigError::file(
        Path::new("/tmp/config.json"),
        "bad key",
        "fix the key",
    ));
    let failed = config_check(&diagnosis);
    assert_eq!(failed.status, Status::Fail);
    assert_eq!(failed.hint.as_deref(), Some("fix the key"));
    assert!(failed.summary.contains("bad key"));

    let mut skipped = passing_diagnosis();
    skipped.skipped.push(ProjectTrustGate::new(
        ProjectRoot::resolve(std::env::temp_dir().as_path()).unwrap(),
        vec!["sandbox.mode".to_owned()],
    ));
    let warned = config_check(&skipped);
    assert_eq!(warned.status, Status::Warn);
    assert!(
        warned
            .hint
            .as_deref()
            .unwrap()
            .contains("servo trust grant")
    );
}

#[test]
fn credentials_check_env_and_secret_sources_without_reading_values() {
    let config = passing_diagnosis();
    let present = BTreeMap::from([("OPENAI_API_KEY".to_owned(), "planted-secret".to_owned())]);
    let pass = credentials_check(
        &config,
        Some(&plugin_diagnosis(Some("keychain"), true)),
        &present,
    );
    assert_eq!(pass.status, Status::Pass);
    assert!(
        !serde_json::to_string(&pass)
            .unwrap()
            .contains("planted-secret")
    );

    let missing = credentials_check(
        &config,
        Some(&plugin_diagnosis(Some("keychain"), true)),
        &BTreeMap::new(),
    );
    assert_eq!(missing.status, Status::Fail);
    assert!(missing.summary.contains("OPENAI_API_KEY"));

    let mut secret = passing_diagnosis();
    secret.roles[0].key = Some(KeySource::Secret("provider/openai".to_owned()));
    let unverified = credentials_check(
        &secret,
        Some(&plugin_diagnosis(Some("keychain"), true)),
        &BTreeMap::new(),
    );
    assert_eq!(unverified.status, Status::Warn);
    assert!(unverified.summary.contains("provider/openai"));
    let unavailable = credentials_check(
        &secret,
        Some(&plugin_diagnosis(None, true)),
        &BTreeMap::new(),
    );
    assert_eq!(unavailable.status, Status::Fail);
    assert!(unavailable.hint.as_deref().unwrap().contains("secrets"));

    let mut default_secret = passing_diagnosis();
    default_secret.roles[0].key = None;
    let fallback = credentials_check(
        &default_secret,
        Some(&plugin_diagnosis(Some("keychain"), true)),
        &BTreeMap::new(),
    );
    assert_eq!(fallback.status, Status::Warn);
    assert!(
        fallback.summary.contains("provider/openai"),
        "a missing role key falls back to provider/<name>: {}",
        fallback.summary
    );
}

#[test]
fn plugins_check_fails_on_issues_and_warns_on_warnings() {
    assert_eq!(plugins_check(None).status, Status::Skip);
    let pass = PluginDiagnosis {
        plugins: vec![PluginDiagnosisEntry {
            id: "core".to_owned(),
            version: "1".to_owned(),
            enabled: true,
            issues: Vec::new(),
        }],
        ..PluginDiagnosis::default()
    };
    assert_eq!(plugins_check(Some(&pass)).status, Status::Pass);
    let warn = PluginDiagnosis {
        warnings: vec!["something to review".to_owned()],
        ..pass.clone()
    };
    assert_eq!(plugins_check(Some(&warn)).status, Status::Warn);
    let fail = PluginDiagnosis {
        plugins: vec![PluginDiagnosisEntry {
            id: "broken".to_owned(),
            version: "1".to_owned(),
            enabled: true,
            issues: vec![PluginError::new("it broke", "fix it")],
        }],
        ..pass
    };
    let failed = plugins_check(Some(&fail));
    assert_eq!(failed.status, Status::Fail);
    assert!(failed.hint.as_deref().unwrap().contains("fix it"));
}

#[test]
fn trust_check_covers_outside_untrusted_trusted_and_failure() {
    assert_eq!(trust_check(TrustProbe::Outside).status, Status::Skip);
    assert_eq!(
        trust_check(TrustProbe::Resolved {
            root: PathBuf::from("/repo"),
            store: PathBuf::from("/home/.servo/trust.json"),
            trusted: true,
        })
        .status,
        Status::Pass
    );
    let warn = trust_check(TrustProbe::Resolved {
        root: PathBuf::from("/repo"),
        store: PathBuf::from("/home/.servo/trust.json"),
        trusted: false,
    });
    assert_eq!(warn.status, Status::Warn);
    assert!(warn.hint.unwrap().contains("servo trust grant"));
    let fail = trust_check(TrustProbe::Failed {
        root: Some(PathBuf::from("/repo")),
        store: None,
        problem: "trust file is malformed".to_owned(),
        hint: "fix or remove it".to_owned(),
    });
    assert_eq!(fail.status, Status::Fail);
    assert_eq!(fail.hint.as_deref(), Some("fix or remove it"));
}

#[test]
fn terminal_check_reports_color_and_streams_without_failing() {
    let facts = TerminalFacts {
        stdin_tty: true,
        stdout_tty: true,
        stderr_tty: false,
        no_color: true,
        dumb_term: false,
        truecolor: true,
        size: Some((120, 40)),
    };
    let result = terminal_check(&facts);
    assert_eq!(result.status, Status::Pass);
    assert!(result.summary.contains("NO_COLOR"));
    assert!(result.summary.contains("truecolor"));
    assert!(result.summary.contains("120x40"));
    assert_eq!(result.data["color"]["stdout_eligible"], false);
}

#[test]
fn git_check_classifies_outside_and_inside_repository_outcomes() {
    let output = |success: bool, stdout: &str, stderr: &str| GitOutcome::Output {
        success,
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
    };
    let good_version = output(true, "git version 2.45.0\n", "");
    let no_repo = output(
        false,
        "",
        "fatal: not a git repository (or any of the parent directories): .git\n",
    );
    let outside = git_check(
        &GitProbe {
            version: good_version.clone(),
            toplevel: no_repo.clone(),
        },
        None,
    );
    assert_eq!(outside.status, Status::Pass);
    assert_eq!(outside.data["version"], "2.45.0");
    assert_eq!(outside.data["inside_repository"], false);

    let inside = git_check(
        &GitProbe {
            version: good_version.clone(),
            toplevel: output(true, "/work/repo\n", ""),
        },
        Some(Path::new("/work/repo")),
    );
    assert_eq!(inside.status, Status::Pass);
    assert_eq!(inside.data["repository_root"], "/work/repo");

    let broken_inside = git_check(
        &GitProbe {
            version: good_version.clone(),
            toplevel: no_repo,
        },
        Some(Path::new("/work/repo")),
    );
    assert_eq!(broken_inside.status, Status::Fail);

    let missing = git_check(
        &GitProbe {
            version: GitOutcome::Unavailable("not found".to_owned()),
            toplevel: output(false, "", ""),
        },
        None,
    );
    assert_eq!(missing.status, Status::Warn);
    assert_eq!(
        git_check(
            &GitProbe {
                version: GitOutcome::TimedOut,
                toplevel: GitOutcome::TimedOut,
            },
            Some(Path::new("/work/repo")),
        )
        .status,
        Status::Fail
    );
}

#[test]
fn log_check_reports_unresolved_and_read_only_status() {
    let fail = log_check(LogProbe::UnresolvedHome);
    assert_eq!(fail.status, Status::Fail);
    let pass = log_check(LogProbe::Ready {
        path: PathBuf::from("/home/.servo/logs/servo.log"),
        size_bytes: 42,
        next_rotation_at: "2026-01-02T00:00:00Z".to_owned(),
    });
    assert_eq!(pass.status, Status::Pass);
    assert_eq!(pass.data["size_bytes"], 42);
}

#[test]
fn install_check_passes_when_readable_and_fails_with_a_problem() {
    let pass = install_check(&InstallFacts {
        version: "0.9.0".to_owned(),
        version_line: "0.9.0 (aarch64-apple-darwin)".to_owned(),
        target: "aarch64-apple-darwin".to_owned(),
        executable: Some(PathBuf::from("/usr/local/bin/servo")),
        size_bytes: Some(10),
        problem: None,
    });
    assert_eq!(pass.status, Status::Pass);
    let fail = install_check(&InstallFacts {
        version: "0.9.0".to_owned(),
        version_line: "0.9.0 (aarch64-apple-darwin)".to_owned(),
        target: "aarch64-apple-darwin".to_owned(),
        executable: None,
        size_bytes: None,
        problem: Some("cannot read".to_owned()),
    });
    assert_eq!(fail.status, Status::Fail);
}

use std::time::Instant;

use super::*;
use servo_agent_core::{PluginDiagnosisEntry, ProjectContent, ProjectRoot};
use servo_agent_plugin_sdk::ConfigScope;

fn passing_diagnosis() -> ConfigDiagnosis {
    ConfigDiagnosis {
        layers: vec![ConfigLayerDiagnosis {
            scope: ConfigScope::User,
            path: PathBuf::from("/tmp/config.json"),
            state: ConfigLayerState::Loaded,
            skipped_keys: Vec::new(),
            ignored_keys: Vec::new(),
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
            sandbox_mode_is_default: false,
            sandbox_network: servo_agent_plugin_sdk::NetworkPolicy::default(),
            reviewer: None,
            permissions: servo_agent_core::PermissionsConfig::default(),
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
        reviews: true,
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
        warnings: vec![servo_agent_plugin_sdk::Warning::new(
            "something to review",
            "review it",
        )],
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
    let output = |success: bool, stdout: &str, stderr: &str| ProbeOutcome::Output {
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
            version: ProbeOutcome::Unavailable("not found".to_owned()),
            toplevel: output(false, "", ""),
        },
        None,
    );
    assert_eq!(missing.status, Status::Warn);
    assert_eq!(
        git_check(
            &GitProbe {
                version: ProbeOutcome::TimedOut,
                toplevel: ProbeOutcome::TimedOut,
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
        looked: Looked::default(),
        problem: None,
    });
    assert_eq!(pass.status, Status::Pass);
    assert!(!pass.summary.contains("newer one"), "{}", pass.summary);
    let fail = install_check(&InstallFacts {
        version: "0.9.0".to_owned(),
        version_line: "0.9.0 (aarch64-apple-darwin)".to_owned(),
        target: "aarch64-apple-darwin".to_owned(),
        executable: None,
        size_bytes: None,
        looked: Looked::default(),
        problem: Some("cannot read".to_owned()),
    });
    assert_eq!(fail.status, Status::Fail);
}

#[test]
fn the_install_check_says_what_the_last_look_found() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("cache")).unwrap();
    let said = |looked: &str| {
        std::fs::write(home.path().join("cache/update.json"), looked).unwrap();
        install_check(&InstallFacts {
            looked: Looked::read(home.path()),
            problem: None,
            ..current_install()
        })
    };
    let found = said(r#"{"tried": 1798761600, "found": "0.99.0"}"#);
    assert!(
        found
            .summary
            .ends_with("newest release seen: 0.99.0, on 2027-01-01 00:00 UTC"),
        "{}",
        found.summary
    );
    assert_eq!(found.data["newest_version"], "0.99.0");
    assert_eq!(
        found.data["newest_version_checked_at"],
        "2027-01-01T00:00:00Z"
    );
    let failed = said(r#"{"tried": 1798761600}"#);
    assert!(failed.summary.contains("last look for a newer one"));
}

fn layer(state: ConfigLayerState, skipped_keys: &[&str]) -> ConfigLayerDiagnosis {
    ConfigLayerDiagnosis {
        scope: ConfigScope::User,
        path: PathBuf::from("/tmp/config.json"),
        state,
        skipped_keys: skipped_keys.iter().map(|key| (*key).to_owned()).collect(),
        ignored_keys: Vec::new(),
    }
}

fn gate(keys: &[&str]) -> ProjectTrustGate {
    ProjectTrustGate::new(
        ProjectRoot::resolve(std::env::temp_dir().as_path()).unwrap(),
        keys.iter().map(|key| (*key).to_owned()).collect(),
    )
}

#[test]
fn config_names_each_layer_state_and_the_keys_an_untrusted_layer_held_back() {
    let mut diagnosis = passing_diagnosis();
    diagnosis.layers = vec![
        layer(ConfigLayerState::Missing, &[]),
        layer(ConfigLayerState::SkippedUntrusted, &["sandbox.mode"]),
        layer(
            ConfigLayerState::Invalid {
                problem: "expected a comma".to_owned(),
                hint: "fix the JSON".to_owned(),
            },
            &[],
        ),
    ];

    let result = config_check(&diagnosis);

    let layers = result.data["layers"].as_array().unwrap();
    assert_eq!(layers[0]["state"], "missing");
    assert_eq!(layers[0].get("skipped_keys"), None);
    assert_eq!(layers[1]["state"], "skipped_untrusted");
    assert_eq!(layers[1]["skipped_keys"][0], "sandbox.mode");
    assert_eq!(layers[2]["state"], "invalid");
    assert_eq!(layers[2]["problem"], "expected a comma");
    assert_eq!(layers[2]["hint"], "fix the JSON");
}

#[test]
fn config_lists_the_experimental_settings_this_build_ignores_and_still_passes() {
    let mut diagnosis = passing_diagnosis();
    let mut user = layer(ConfigLayerState::Loaded, &[]);
    user.ignored_keys = vec!["experimental.jobs.new".to_owned()];
    diagnosis.layers = vec![user];

    let result = config_check(&diagnosis);

    assert_eq!(result.status, Status::Pass);
    assert_eq!(
        result.data["layers"][0]["ignored_keys"][0],
        "experimental.jobs.new"
    );
    assert_eq!(
        result.data["details"][0],
        "/tmp/config.json: this version of Servo ignores experimental.jobs.new"
    );
}

#[test]
fn config_counts_several_errors_and_leads_with_the_first() {
    let mut diagnosis = passing_diagnosis();
    diagnosis.errors = vec![
        ConfigError::global("no provider is configured", "add one"),
        ConfigError::file(Path::new("/tmp/config.json"), "bad key", "fix the key"),
    ];

    let result = config_check(&diagnosis);

    assert_eq!(result.status, Status::Fail);
    assert_eq!(
        result.summary,
        "2 configuration errors: no provider is configured"
    );
    assert_eq!(result.hint.as_deref(), Some("add one"));
    assert_eq!(result.data["errors"].as_array().unwrap().len(), 2);
    assert_eq!(
        result.data["details"][1], "/tmp/config.json: bad key",
        "a file error names its file"
    );
}

#[test]
fn an_untrusted_project_with_no_gated_keys_is_still_a_warning() {
    let mut diagnosis = passing_diagnosis();
    diagnosis.skipped = vec![gate(&[])];

    let result = config_check(&diagnosis);

    assert_eq!(result.status, Status::Warn);
    assert_eq!(
        result.summary,
        "project configuration was skipped because the project is untrusted"
    );
    let detail = result.data["details"][0].as_str().unwrap();
    assert!(
        detail.ends_with("skipped: all trust-gated settings"),
        "{detail}"
    );
}

#[test]
fn config_without_settings_or_a_model_reports_no_providers_and_no_sandbox() {
    let mut diagnosis = passing_diagnosis();
    diagnosis.settings = None;
    diagnosis.model = None;

    let result = config_check(&diagnosis);

    assert_eq!(result.summary, "configuration loaded");
    assert_eq!(result.data["settings_loaded"], false);
    assert_eq!(result.data["sandbox_mode"], Value::Null);
    assert_eq!(result.data["providers"], json!([]));
}

#[test]
fn plugin_errors_outrank_plugin_issues_and_are_all_counted() {
    let diagnosis = PluginDiagnosis {
        plugins: vec![PluginDiagnosisEntry {
            id: "mcp".to_owned(),
            version: "1".to_owned(),
            enabled: true,
            issues: vec![PluginError::new("bad server", "fix the server")],
        }],
        errors: vec![PluginError::new("two secret stores", "disable one")],
        warnings: Vec::new(),
        secret_store_id: None,
        reviews: true,
    };

    let result = plugins_check(Some(&diagnosis));

    assert_eq!(result.status, Status::Fail);
    assert_eq!(result.summary, "2 plugin problems: two secret stores");
    assert_eq!(result.hint.as_deref(), Some("disable one"));
    assert_eq!(
        result.data["details"],
        json!(["two secret stores", "mcp: bad server"])
    );
}

#[test]
fn several_plugin_warnings_are_counted_and_disabled_plugins_reported() {
    let entry = |id: &str, enabled: bool| PluginDiagnosisEntry {
        id: id.to_owned(),
        version: "1".to_owned(),
        enabled,
        issues: Vec::new(),
    };
    let mut diagnosis = PluginDiagnosis {
        plugins: vec![entry("a", true), entry("b", false)],
        ..PluginDiagnosis::default()
    };
    assert_eq!(
        plugins_check(Some(&diagnosis)).summary,
        "1 plugins enabled; 1 disabled"
    );

    diagnosis.warnings = vec![
        servo_agent_plugin_sdk::Warning::new("first", "review it"),
        servo_agent_plugin_sdk::Warning::new("second", "review it"),
    ];
    let warned = plugins_check(Some(&diagnosis));

    assert_eq!(warned.status, Status::Warn);
    assert_eq!(warned.summary, "2 plugin warnings: first");
    assert_eq!(
        warned.data["details"],
        json!(["warning: first", "warning: second"])
    );
}

fn secret_role(role: &str, provider: &str) -> RoleDiagnosis {
    RoleDiagnosis {
        role: role.to_owned(),
        provider: provider.to_owned(),
        model: "m".to_owned(),
        key: None,
    }
}

#[test]
fn credentials_are_skipped_when_there_is_nothing_to_check() {
    let mut unloaded = passing_diagnosis();
    unloaded.settings = None;
    let skipped = credentials_check(&unloaded, None, &BTreeMap::new());
    assert_eq!(skipped.status, Status::Skip);
    assert_eq!(skipped.data["reason"], "config unavailable");

    let mut empty = passing_diagnosis();
    empty.settings.as_mut().unwrap().providers.clear();
    empty.roles.clear();
    let nothing = credentials_check(&empty, None, &BTreeMap::new());
    assert_eq!(nothing.status, Status::Skip);
    assert_eq!(
        nothing.summary,
        "no providers or model roles are configured"
    );
    assert_eq!(nothing.data["secret_store"]["diagnosed"], false);
    assert_eq!(nothing.data["secret_store"]["available"], false);
}

#[test]
fn a_provider_no_role_uses_needs_no_credential() {
    let mut diagnosis = passing_diagnosis();
    diagnosis.roles.clear();

    let result = credentials_check(&diagnosis, None, &BTreeMap::new());

    assert_eq!(result.status, Status::Pass);
    assert_eq!(
        result.summary,
        "no model roles resolved; no credentials required"
    );
    assert_eq!(result.data["key_checks"], json!([]));
}

#[test]
fn roles_sharing_a_key_are_checked_once_and_every_key_must_be_present() {
    let mut diagnosis = passing_diagnosis();
    let role = diagnosis.roles[0].clone();
    diagnosis.roles.push(role.clone());
    let env = BTreeMap::from([("OPENAI_API_KEY".to_owned(), "k".to_owned())]);
    let shared = credentials_check(&diagnosis, None, &env);
    assert_eq!(shared.summary, "the environment credential is set");
    assert_eq!(shared.data["key_checks"].as_array().unwrap().len(), 1);

    let mut other = role;
    other.key = Some(KeySource::Env("OTHER_KEY".to_owned()));
    diagnosis.roles.push(other);
    let both = BTreeMap::from([
        ("OPENAI_API_KEY".to_owned(), "k".to_owned()),
        ("OTHER_KEY".to_owned(), "k".to_owned()),
    ]);
    assert_eq!(
        credentials_check(&diagnosis, None, &both).summary,
        "all 2 environment credentials are set"
    );

    let empty = BTreeMap::from([("OPENAI_API_KEY".to_owned(), String::new())]);
    let missing = credentials_check(&diagnosis, None, &empty);
    assert_eq!(missing.status, Status::Fail);
    assert_eq!(
        missing.summary,
        "2 credential problems: environment variable OPENAI_API_KEY is missing or empty"
    );
}

#[test]
fn a_secret_that_cannot_be_read_says_why() {
    let mut diagnosis = passing_diagnosis();
    diagnosis.roles = vec![secret_role("default", "openai")];
    let why = |plugins: Option<&PluginDiagnosis>| {
        credentials_check(&diagnosis, plugins, &BTreeMap::new()).summary
    };

    assert!(why(None).ends_with("plugin diagnosis is unavailable"));
    assert!(
        why(Some(&plugin_diagnosis(None, false)))
            .ends_with("the secrets plugin is disabled or not present")
    );
    assert!(why(Some(&plugin_diagnosis(None, true))).ends_with("no secret store is registered"));
}

#[test]
fn several_unverified_secrets_are_counted() {
    let mut diagnosis = passing_diagnosis();
    diagnosis.roles = vec![secret_role("default", "a"), secret_role("summary", "b")];

    let result = credentials_check(
        &diagnosis,
        Some(&plugin_diagnosis(Some("keychain"), true)),
        &BTreeMap::new(),
    );

    assert_eq!(result.status, Status::Warn);
    assert!(
        result
            .summary
            .starts_with("2 unverified secret-backed credentials: secret provider/a"),
        "{}",
        result.summary
    );
}

#[test]
fn terminal_color_is_off_for_no_color_a_dumb_term_or_a_pipe() {
    let facts = |stdout_tty, no_color, dumb_term| TerminalFacts {
        stdin_tty: false,
        stdout_tty,
        stderr_tty: false,
        no_color,
        dumb_term,
        truecolor: false,
        size: None,
    };
    let summary = |facts: TerminalFacts| terminal_check(&facts).summary;

    assert!(summary(facts(true, false, false)).contains("(color on)"));
    assert!(summary(facts(true, false, true)).contains("(color off (TERM=dumb))"));
    assert!(summary(facts(true, true, true)).contains("(color off (NO_COLOR))"));
    let piped = summary(facts(false, false, false));
    assert!(piped.contains("stdout pipe (color off)"), "{piped}");
    assert!(piped.contains("no truecolor; size unavailable"), "{piped}");
}

#[test]
fn terminal_facts_read_color_settings_from_the_given_environment() {
    let env = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<BTreeMap<_, _>>()
    };

    let loud = capture_terminal(&env(&[
        ("NO_COLOR", "1"),
        ("TERM", "dumb"),
        ("COLORTERM", "24BIT"),
    ]));
    assert!(loud.no_color && loud.dumb_term && loud.truecolor);

    let quiet = capture_terminal(&env(&[("NO_COLOR", ""), ("TERM", "xterm")]));
    assert!(!quiet.no_color && !quiet.dumb_term && !quiet.truecolor);
}

fn git_output(success: bool, stdout: &str, stderr: &str) -> ProbeOutcome {
    ProbeOutcome::Output {
        success,
        stdout: stdout.to_owned(),
        stderr: stderr.to_owned(),
    }
}

#[test]
fn a_git_that_cannot_report_its_version_names_the_reason() {
    let summary = |version: ProbeOutcome| {
        let probe = GitProbe {
            version,
            toplevel: ProbeOutcome::TimedOut,
        };
        git_check(&probe, None).summary
    };

    assert_eq!(
        summary(git_output(true, "\n", "")),
        "Git could not be checked: git --version printed no version"
    );
    assert_eq!(
        summary(git_output(false, "out", "\n  broken install\nmore")),
        "Git could not be checked: git --version failed: broken install"
    );
    assert_eq!(
        summary(git_output(false, "said on stdout", "  ")),
        "Git could not be checked: git --version failed: said on stdout"
    );
    assert_eq!(
        summary(git_output(false, "", "")),
        "Git could not be checked: git --version failed: git exited unsuccessfully"
    );
    assert_eq!(
        summary(ProbeOutcome::TimedOut),
        "Git could not be checked: git --version timed out"
    );
}

#[test]
fn a_repository_check_that_fails_is_a_failure_only_inside_a_repository() {
    let check = |toplevel: ProbeOutcome, root: Option<&Path>| {
        let probe = GitProbe {
            version: git_output(true, "git version 2.1\n", ""),
            toplevel,
        };
        git_check(&probe, root)
    };
    let inside = Some(Path::new("/work"));

    let blank = check(git_output(true, "\n", ""), None);
    assert_eq!(blank.status, Status::Fail);
    assert!(blank.summary.ends_with("printed no repository root"));

    let slow = check(ProbeOutcome::TimedOut, None);
    assert_eq!(slow.status, Status::Warn);
    assert!(
        slow.summary
            .ends_with("git rev-parse --show-toplevel timed out")
    );
    assert_eq!(slow.data["inside_repository"], false);

    let gone = check(ProbeOutcome::Unavailable("gone".to_owned()), inside);
    assert_eq!(gone.status, Status::Fail);
    assert!(gone.summary.ends_with("git could not be run: gone"));
}

#[test]
fn a_git_version_line_in_an_unknown_shape_is_kept_whole() {
    assert_eq!(git_version("git version 2.45.0 (Apple)"), "2.45.0 (Apple)");
    assert_eq!(git_version("  jit 1.0 "), "jit 1.0");
}

#[test]
fn a_program_that_hangs_is_ended_and_does_not_hold_up_the_report() {
    let begun = Instant::now();
    let mut sleep = Command::new("sleep");
    sleep.arg("60");
    assert_eq!(run_bounded(sleep), ProbeOutcome::TimedOut);
    assert!(begun.elapsed() < Duration::from_secs(30));
}

#[test]
fn a_program_that_leaves_one_holding_its_output_does_not_hold_up_the_report() {
    let begun = Instant::now();
    let mut shell = Command::new("sh");
    shell.args(["-c", "sleep 60 & exit 0"]);
    run_bounded(shell);
    assert!(begun.elapsed() < Duration::from_secs(30));
}

#[test]
fn the_git_probe_reads_a_real_repository_and_a_plain_directory() {
    let dir = tempfile::tempdir().expect("temp dir");
    let plain = git_check(&git_probe(dir.path()), None);
    assert_eq!(plain.status, Status::Pass, "{}", plain.summary);
    assert_eq!(plain.data["inside_repository"], false);

    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).expect("repo dir");
    let init = Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&repo)
        .status()
        .expect("git runs");
    assert!(init.success());
    let inside = git_check(&git_probe(&repo), Some(&repo));

    assert_eq!(inside.status, Status::Pass, "{}", inside.summary);
    let root = inside.data["repository_root"].as_str().expect("root");
    assert_eq!(
        std::fs::canonicalize(root).expect("root exists"),
        std::fs::canonicalize(&repo).expect("repo exists")
    );
}

#[test]
fn the_git_probe_in_a_missing_directory_is_unavailable() {
    let dir = tempfile::tempdir().expect("temp dir");

    let probe = git_probe(&dir.path().join("gone"));

    assert!(
        matches!(probe.version, ProbeOutcome::Unavailable(_)),
        "{probe:?}"
    );
    assert_eq!(git_check(&probe, None).status, Status::Warn);
}

fn home_sources(cwd: &Path, home: &Path) -> Sources {
    Sources::new(cwd).with_env("SERVO_HOME", home.to_str().expect("utf8 path"))
}

#[test]
fn the_trust_probe_follows_the_repository_from_untrusted_to_trusted() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join(".git")).expect("git dir");
    let sources = home_sources(&project, &dir.path().join("home"));
    assert_eq!(
        trust_probe(&home_sources(dir.path(), dir.path())),
        TrustProbe::Outside
    );

    let before = trust_probe(&sources);
    assert!(
        matches!(before, TrustProbe::Resolved { trusted: false, .. }),
        "{before:?}"
    );

    let content = ProjectContent::resolve(&project).expect("content");
    TrustStore::for_env(&sources.env)
        .expect("store")
        .grant(&content)
        .expect("granted");

    let after = trust_probe(&sources);
    assert!(
        matches!(after, TrustProbe::Resolved { trusted: true, .. }),
        "{after:?}"
    );
}

#[test]
fn a_trust_store_that_cannot_be_read_fails_the_trust_check() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(dir.path().join(".git")).expect("git dir");
    let home = dir.path().join("home");
    std::fs::create_dir(&home).expect("home");
    std::fs::write(home.join("trust.json"), "{nope").expect("write");

    let corrupt = trust_probe(&home_sources(dir.path(), &home));
    let TrustProbe::Failed { root, store, .. } = &corrupt else {
        panic!("{corrupt:?}");
    };
    assert!(root.is_some());
    assert!(store.as_ref().expect("store").ends_with("trust.json"));
    assert_eq!(trust_check(corrupt).status, Status::Fail);

    let homeless = trust_probe(&Sources::new(dir.path()));
    let TrustProbe::Failed { store: None, .. } = &homeless else {
        panic!("{homeless:?}");
    };
}

#[test]
fn a_project_that_cannot_be_read_fails_the_trust_check_without_naming_a_store() {
    use std::os::unix::fs::PermissionsExt as _;

    let checkouts = crate::checkouts::Checkouts::trusted();
    let config = checkouts.main().join(".servo.json");
    let mode = |mode| {
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(mode)).expect("mode");
    };

    mode(0o000);
    let probe = trust_probe(&checkouts.sources(&checkouts.main()));
    mode(0o644);

    let TrustProbe::Failed {
        root: None,
        store: None,
        problem,
        ..
    } = &probe
    else {
        panic!("{probe:?}");
    };
    assert!(problem.contains(".servo.json"), "{problem}");
    assert_eq!(trust_check(probe).status, Status::Fail);
}

#[test]
fn the_log_probe_reports_the_active_log_without_creating_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let home = dir.path().join("home");
    let sources = home_sources(dir.path(), &home);
    assert_eq!(
        log_probe(&Sources::new(dir.path())),
        LogProbe::UnresolvedHome
    );

    let LogProbe::Ready {
        path, size_bytes, ..
    } = log_probe(&sources)
    else {
        panic!("a set home resolves");
    };
    assert!(path.starts_with(&home), "{path:?}");
    assert_eq!(size_bytes, 0);
    assert!(!home.exists(), "a probe creates nothing");

    std::fs::create_dir_all(path.parent().expect("logs dir")).expect("logs");
    std::fs::write(&path, "12345").expect("log");
    let LogProbe::Ready { size_bytes, .. } = log_probe(&sources) else {
        panic!("a set home resolves");
    };
    assert_eq!(size_bytes, 5);
}

#[test]
fn a_home_that_cannot_be_resolved_fails_the_log_check() {
    let result = log_check(LogProbe::InvalidHome {
        home: PathBuf::from("state"),
        reason: "no current directory".to_owned(),
    });

    assert_eq!(result.status, Status::Fail);
    assert_eq!(
        result.summary,
        "the Servo home state could not be resolved: no current directory"
    );
    assert_eq!(result.data["error"], "no current directory");
}

#[test]
fn the_running_executable_passes_the_install_check() {
    let facts = current_install();

    let result = install_check(&facts);

    assert_eq!(result.status, Status::Pass, "{}", result.summary);
    assert_eq!(
        facts.executable.as_deref(),
        std::env::current_exe().ok().as_deref()
    );
    assert!(facts.size_bytes.expect("size") > 0);
}

/// A diagnosis whose config guards a file under `sandbox`.
fn guarding(sandbox: &str) -> ConfigDiagnosis {
    let mut diagnosis = passing_diagnosis();
    let settings = diagnosis.settings.as_mut().expect("settings");
    settings.sandbox_mode = sandbox.to_owned();
    settings.permissions.mode = servo_agent_plugin_sdk::PermissionMode::Manual;
    settings
        .permissions
        .files
        .push(servo_agent_core::GuardedFile {
            rule: servo_agent_plugin_sdk::FileRule::new(
                servo_agent_plugin_sdk::PathGlob::parse("migrations/**").expect("a glob"),
                servo_agent_plugin_sdk::PermissionAccess::Write,
                servo_agent_plugin_sdk::PermissionVerdict::Ask,
            ),
            source: None,
        });
    diagnosis
}

#[test]
fn permissions_say_what_holds_and_warn_when_only_a_commands_words_are_checked() {
    let plain = permissions_check(&passing_diagnosis());
    assert_eq!(plain.status, Status::Pass);
    assert_eq!(plain.summary, "mode all, no entries");

    let held = permissions_check(&guarding("macos"));
    assert_eq!(held.status, Status::Pass);
    assert_eq!(held.summary, "mode manual, 0 command entries, 1 file entry");
    assert_eq!(held.data["files_enforced"], true);

    let words_only = permissions_check(&guarding("none"));
    assert_eq!(words_only.status, Status::Warn);
    assert!(words_only.summary.contains("checked in commands only"));
    assert!(words_only.hint.is_some());

    let mut reviewed = passing_diagnosis();
    let settings = reviewed.settings.as_mut().expect("settings");
    settings.reviewer = Some(servo_agent_core::ReviewerModel {
        model: servo_agent_core::ResolvedModel {
            provider: "jev".to_owned(),
            id: "jev-1.13".to_owned(),
        },
        chosen_by: "model.permissions".to_owned(),
        stands_in_for: None,
    });
    let unused = permissions_check(&reviewed);
    assert_eq!(unused.summary, "mode all, no entries");
    let settings = reviewed.settings.as_mut().expect("settings");
    settings.permissions.mode = servo_agent_plugin_sdk::PermissionMode::Auto;
    let auto = permissions_check(&reviewed);
    assert_eq!(
        auto.summary,
        "mode auto, no entries, reviewed by jev/jev-1.13 from model.permissions"
    );
    assert_eq!(auto.data["reviewer"]["model"], "jev/jev-1.13");

    let mut unread = passing_diagnosis();
    unread.settings = None;
    assert_eq!(permissions_check(&unread).status, Status::Skip);
}

#[test]
fn storage_warns_when_the_limit_cannot_be_met_or_the_disk_is_nearly_full() {
    let fine = Health {
        total: 4 << 30,
        limit: Some(16 << 30),
        free: Some(100 << 30),
        least: 1 << 30,
        unknown: None,
        memory: memory::Sessions::default(),
    };
    let said = |health: Health| {
        let result = storage_check(Some(Ok(health)));
        (result.status, result.summary)
    };
    let (status, line) = said(fine.clone());
    assert_eq!(status, Status::Pass);
    assert_eq!(
        line,
        "stored sessions take 4.0 GiB of 16 GiB; 100 GiB free on the disk"
    );
    let (status, line) = said(Health {
        memory: memory::Sessions {
            running: 2,
            bytes: Some(180 << 20),
        },
        ..fine.clone()
    });
    assert_eq!(status, Status::Pass);
    assert!(
        line.ends_with("disk; 2 sessions running, using 180 MiB of memory"),
        "{line}"
    );
    for (health, expected) in [
        (
            Health {
                limit: Some(1 << 20),
                ..fine.clone()
            },
            "the limit cannot be met",
        ),
        (
            Health {
                free: Some(5 << 20),
                ..fine.clone()
            },
            "which is little",
        ),
        (
            Health {
                unknown: Some(("logs".to_owned(), "the kinds are jobs".to_owned())),
                ..fine.clone()
            },
            "\"logs\"",
        ),
    ] {
        let (status, line) = said(health);
        assert_eq!(status, Status::Warn);
        assert!(line.contains(expected), "{line}");
    }
    assert_eq!(storage_check(None).status, Status::Skip);
    let unread = storage_check(Some(Err(Fail::new("no store", "make one"))));
    assert_eq!(unread.status, Status::Warn);
}

#[test]
fn the_service_of_the_automations_is_looked_at_when_there_should_be_one() {
    let said = |on, program: Option<bool>, runs| {
        automations_check(Some(AutomationsProbe {
            on,
            program: program.map(|there| ("/opt/servo".into(), there)),
            runs,
        }))
    };
    assert_eq!(automations_check(None), None);
    assert_eq!(said(Ok(Some(false)), None, None), None);
    let fine = said(Ok(Some(true)), Some(true), Some(true)).expect("it is said");
    assert_eq!(fine.status, Status::Pass);
    assert_eq!(fine.data["running"], true);
    for program in [None, Some(true)] {
        let closed = said(Ok(None), program, None).expect("it is said");
        assert_eq!(closed.status, Status::Skip);
        assert!(closed.data["any_on"].is_null());
    }
    for (check, expected) in [
        (said(Ok(None), Some(false), None), "which is gone"),
        (said(Ok(Some(true)), None, None), "is not installed"),
        (
            said(Ok(Some(true)), Some(false), Some(true)),
            "/opt/servo, which is gone",
        ),
        (
            said(Ok(Some(false)), Some(false), None),
            "/opt/servo, which is gone",
        ),
        (
            said(Ok(Some(true)), Some(true), Some(false)),
            "does not run",
        ),
        (said(Ok(Some(true)), Some(true), None), "it is not known"),
        (said(Err("no home".to_owned()), None, None), "no home"),
    ] {
        let check = check.expect("it is said");
        assert_eq!(check.status, Status::Warn, "{expected}");
        assert!(check.summary.contains(expected), "{}", check.summary);
    }
}

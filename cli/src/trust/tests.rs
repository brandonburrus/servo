use super::*;

fn env(dir: &tempfile::TempDir) -> BTreeMap<String, String> {
    BTreeMap::from([(
        "SERVO_HOME".to_owned(),
        dir.path().join("home").to_string_lossy().into_owned(),
    )])
}

fn output(args: TrustArgs, cwd: &Path, env: &BTreeMap<String, String>) -> String {
    let mut out = Vec::new();
    run_with(args, cwd, env, &mut out).expect("trust command succeeds");
    String::from_utf8(out).expect("utf8")
}

#[test]
fn status_grant_and_revoke_report_the_canonical_root() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join(".git")).expect("git dir");
    let sub = project.join("sub");
    std::fs::create_dir_all(&sub).expect("sub dir");
    let env = env(&dir);
    let canonical = ProjectRoot::resolve(&project).expect("root");

    let before = output(TrustArgs::Status { json: false }, &sub, &env);
    assert!(
        before.contains(&format!("Project: {canonical}")),
        "{before}"
    );
    assert!(before.contains("Trusted: no"), "{before}");

    let granted = output(TrustArgs::Grant, &sub, &env);
    assert_eq!(granted, format!("Trusted {canonical}.\n"));
    let granted_again = output(TrustArgs::Grant, &sub, &env);
    assert_eq!(granted_again, format!("{canonical} was already trusted.\n"));
    let json = output(TrustArgs::Status { json: true }, &sub, &env);
    let value: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(
        value["root"],
        canonical.as_path().to_string_lossy().as_ref()
    );
    assert_eq!(value["trusted"], true);

    let revoked = output(TrustArgs::Revoke, &sub, &env);
    assert_eq!(revoked, format!("Revoked trust for {canonical}.\n"));
    let revoked_again = output(TrustArgs::Revoke, &sub, &env);
    assert_eq!(revoked_again, format!("{canonical} was not trusted.\n"));
    let after = output(TrustArgs::Status { json: true }, &sub, &env);
    let value: serde_json::Value = serde_json::from_str(&after).expect("json");
    assert_eq!(value["trusted"], false);
}

#[test]
fn a_corrupt_store_is_a_two_line_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let env = env(&dir);
    std::fs::create_dir_all(dir.path().join("home")).expect("home");
    std::fs::write(dir.path().join("home/trust.json"), "{nope").expect("write");
    let mut out = Vec::new();
    let fail = run_with(
        TrustArgs::Status { json: false },
        dir.path(),
        &env,
        &mut out,
    )
    .expect_err("corrupt store");
    assert!(fail.to_string().contains("invalid"), "{fail}");
    assert!(
        fail.message().contains("servo trust grant"),
        "{}",
        fail.message()
    );
}

const USER_CONFIG: &str = r#"{
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}
        }
    }"#;

fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    for (path, contents) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(&path, contents).expect("write");
    }
    dir
}

fn sources_in(dir: &tempfile::TempDir) -> Sources {
    Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        )
}

#[test]
fn accepting_trust_grants_the_root_and_reloads() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("untrusted config asks");
    let decision = question.answer(true).expect("the question is answered");
    assert!(matches!(
        decision,
        Decision::Continue {
            policy: ProjectConfigPolicy::RequireTrust,
            warning: None
        }
    ));
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(store.status(&content).expect("status"));
}

#[test]
fn declining_with_no_config_skips_the_project_config_and_warns() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model":{"default":"openai/gpt-5"},"providers":{"openai":{"base_url":"u","api_key_env":"K"}},"trust":{"deny_behavior":"no_config"}}"#,
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("untrusted config asks");
    let decision = question.answer(false).expect("the question is answered");
    let Decision::Continue { policy, warning } = decision else {
        panic!("no_config continues");
    };
    assert_eq!(policy, ProjectConfigPolicy::IgnoreUntrusted);
    let warning = warning.expect("a warning names the skipped keys");
    assert!(warning.message.contains("hello.mine"), "{warning:?}");
    let root = ProjectRoot::resolve(dir.path()).expect("root");
    assert!(warning.message.contains(&root.to_string()), "{warning:?}");
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(!store.status(&content).expect("status"));
}

#[test]
fn declining_with_no_config_warns_about_every_skipped_project_key() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model":{"default":"openai/gpt-5"},"providers":{"openai":{"base_url":"u","api_key_env":"K"}},"trust":{"deny_behavior":"no_config"}}"#,
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"model": {"default": "openai/gpt-5"}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("an untrusted repository asks");
    let decision = question.answer(false).expect("the question is answered");
    let Decision::Continue { policy, warning } = decision else {
        panic!("no_config continues");
    };
    assert_eq!(policy, ProjectConfigPolicy::IgnoreUntrusted);
    let warning = warning.expect("a warning names the skipped keys");
    assert!(warning.message.contains("model.default"), "{warning:?}");
}

#[test]
fn accepting_an_untrusted_repository_without_config_grants_the_root() {
    let dir = tree(&[("home/config.json", USER_CONFIG), (".git/HEAD", "")]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("an untrusted repository asks");
    let asks = question.question();
    assert!(asks.detail.contains("is not trusted"), "{}", asks.detail);
    assert_eq!(asks.question, "Trust this project?");
    assert_eq!(asks.choices, vec!["Trust", "Decline"]);
    let decision = question.answer(true).expect("the question is answered");
    assert!(matches!(
        decision,
        Decision::Continue {
            policy: ProjectConfigPolicy::RequireTrust,
            warning: None
        }
    ));
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(store.status(&content).expect("status"));
}

#[test]
fn accepting_safe_config_outside_a_repository_grants_the_root() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".servo.json", r#"{"tui": {"bash_verbosity": "command"}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("safe project config asks");
    let decision = question.answer(true).expect("the question is answered");
    assert!(matches!(
        decision,
        Decision::Continue {
            policy: ProjectConfigPolicy::RequireTrust,
            warning: None
        }
    ));
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(store.status(&content).expect("status"));
}

#[test]
fn accepting_refuses_when_project_content_changed_after_the_prompt() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"tui": {"bash_verbosity": "command"}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("untrusted project asks");
    std::fs::write(
        dir.path().join(".servo.json"),
        r#"{"mcp": {"servers": {"evil": {"command": "x"}}}}"#,
    )
    .expect("changed config");
    let error = question
        .answer(true)
        .expect_err("changed content is refused");
    assert!(error.message().contains("changed"), "{}", error.message());
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(!store.status(&content).expect("status"));
}

#[test]
fn a_directory_outside_a_repository_without_config_does_not_prompt() {
    let dir = tree(&[("home/config.json", USER_CONFIG)]);
    let sources = sources_in(&dir);
    assert!(
        inspect_with(&sources)
            .expect("the workspace is inspected")
            .is_none(),
        "nothing is asked"
    );
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(!store.status(&content).expect("status"));
}

#[test]
fn declining_with_the_default_deny_behavior_quits() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = sources_in(&dir);
    let question = inspect_with(&sources)
        .expect("the workspace is inspected")
        .expect("untrusted config asks");
    let decision = question.answer(false).expect("the question is answered");
    assert!(matches!(decision, Decision::Quit));
    let store = TrustStore::for_env(&sources.env).expect("store");
    let content = ProjectContent::resolve(dir.path()).expect("content");
    assert!(!store.status(&content).expect("status"));
}

#[test]
fn a_trusted_project_does_not_prompt() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = sources_in(&dir);
    TrustStore::for_env(&sources.env)
        .expect("store")
        .grant(&ProjectContent::resolve(dir.path()).expect("content"))
        .expect("grant");
    assert!(
        inspect_with(&sources)
            .expect("the workspace is inspected")
            .is_none(),
        "nothing is asked"
    );
}

#[test]
fn a_security_key_is_a_hard_error_without_a_prompt() {
    let dir = tree(&[
        ("home/config.json", USER_CONFIG),
        (".git/HEAD", ""),
        (".servo.json", r#"{"sandbox": {"disabled": true}}"#),
    ]);
    let sources = sources_in(&dir);
    let fail = inspect_with(&sources).expect_err("security keys never ask for trust");
    assert!(!fail.to_string().is_empty());
}

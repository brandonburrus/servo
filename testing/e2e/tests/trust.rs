//! Project trust across real processes: the headless refusal, the `servo trust`
//! command, and the trust file it writes.

#![cfg(unix)]

use std::process::Stdio;

use servo_agent_e2e::common::agents::Workspace;
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply};

fn project(scratch: &tempfile::TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    (home, project)
}

fn mode_620(path: &std::path::Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
}

/// Without a trust grant the headless run refuses before any model call, names
/// the project and its gated keys, and never prompts.
#[test]
fn a_headless_run_refuses_an_untrusted_project_without_prompting() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let mock = Mock::start(Vec::new());

    let out = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let root = project.canonicalize().expect("canonical project");
    assert!(
        stderr.contains(&format!("project {} is not trusted", root.display())),
        "{stderr}"
    );
    assert!(stderr.contains("secrets"), "{stderr}");
    assert!(stderr.contains("servo trust grant"), "{stderr}");
    assert!(!stdout.contains("Trust this project"), "{stdout}");
    assert!(
        !home.join("sessions").exists(),
        "a refused run must not create a session"
    );
    assert!(mock.requests().is_empty());
}

/// `servo trust` reports, grants, and revokes the canonical project root, and a
/// grant lets the next headless run proceed.
#[test]
fn trust_grant_lets_the_next_run_proceed_and_the_store_is_private() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let root = project.canonicalize().expect("canonical project");
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("trusted answer".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }]);

    let trust = |args: &[&str]| -> std::process::Output {
        harness::command(&project, &mock.base_url())
            .env("HOME", &home)
            .env("SERVO_HOME", &home)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo trust runs")
    };

    let status = trust(&["trust", "status", "--json"]);
    assert_eq!(status.status.code(), Some(0), "{status:?}");
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).expect("status json");
    assert_eq!(value["root"], root.to_string_lossy().as_ref());
    assert_eq!(value["trusted"], false);

    let grant = trust(&["trust", "grant"]);
    assert_eq!(grant.status.code(), Some(0), "{grant:?}");
    assert!(
        String::from_utf8_lossy(&grant.stdout).contains(&format!("Trusted {}.", root.display())),
        "{grant:?}"
    );
    assert_eq!(
        mode_620(&home.join("trust.json")),
        Some(0o600),
        "the trust store is readable only by its owner"
    );

    let status = trust(&["trust", "status", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).expect("status json");
    assert_eq!(value["trusted"], true);

    let run = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(run.status.code(), Some(0), "{run:?}");
    assert_eq!(mock.requests().len(), 1, "{:?}", mock.failures());

    let revoke = trust(&["trust", "revoke"]);
    assert_eq!(revoke.status.code(), Some(0), "{revoke:?}");
    let after = trust(&["trust", "status", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&after.stdout).expect("status json");
    assert_eq!(value["trusted"], false);
}

/// A corrupt store fails closed when trust is consulted, and is ignored when
/// the project config sets nothing gated.
#[test]
fn a_corrupt_trust_store_only_fails_when_a_project_config_is_gated() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    std::fs::write(home.join("trust.json"), "{nope").expect("a corrupt store");
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#)
        .expect("a gated project config");
    let mock = Mock::start(Vec::new());

    let out = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("trust"), "{stderr}");
    assert!(stderr.contains("servo trust grant"), "{stderr}");

    std::fs::remove_file(project.join(".servo.json")).expect("remove config");
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("ungated answer".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }]);
    let out = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(mock.requests().len(), 1);
}

/// Trust binds the project's content, not its path: editing `.servo.json` or a
/// tracked project skill revokes the next run until it is granted again.
#[test]
fn changing_project_content_invalidates_trust() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a config");
    let mock = Mock::start(Vec::new());
    let trust = |args: &[&str]| -> std::process::Output {
        harness::command(&project, &mock.base_url())
            .env("HOME", &home)
            .env("SERVO_HOME", &home)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo trust runs")
    };
    let grant = trust(&["trust", "grant"]);
    assert_eq!(grant.status.code(), Some(0), "{grant:?}");

    std::fs::write(
        project.join(".servo.json"),
        r#"{"secrets": {"changed": true}}"#,
    )
    .expect("changed config");
    let status = trust(&["trust", "status", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).expect("status json");
    assert_eq!(value["trusted"], false, "{value}");

    let run = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(run.status.code(), Some(2), "{run:?}");
    assert!(
        String::from_utf8_lossy(&run.stderr).contains("not trusted"),
        "{run:?}"
    );

    let stores = std::fs::read_to_string(home.join("trust.json")).expect("store");
    let store: serde_json::Value = serde_json::from_str(&stores).expect("store json");
    assert_eq!(store["version"], 2, "{store}");
    assert_eq!(
        store["trusted"][0]["content_sha256"]
            .as_str()
            .expect("digest")
            .len(),
        64
    );
}

/// A trusted skill is trusted by its name, so tuning it does not ask again. A new one does.
#[test]
fn a_changed_skill_stays_trusted_and_a_new_one_asks() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    let scripts = project.join(".agents/skills/review/scripts");
    std::fs::create_dir_all(scripts.join("__pycache__")).expect("a skill");
    std::fs::write(
        scripts.with_file_name("SKILL.md"),
        "---\nname: review\ndescription: Reviews a change.\n---\nRun scripts/check.py.\n",
    )
    .expect("instructions");
    std::fs::write(scripts.join("check.py"), "print('safe')").expect("a script");
    let trust = |action: &str| -> String {
        let out = harness::command(&project, "http://127.0.0.1:9")
            .env("HOME", &home)
            .env("SERVO_HOME", &home)
            .args(["trust", action])
            .stdin(Stdio::null())
            .output()
            .expect("servo trust runs");
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(out.stdout).expect("text")
    };
    trust("grant");
    std::fs::write(scripts.join("__pycache__/check.pyc"), "cache").expect("a cache");
    assert!(trust("status").contains("Trusted: yes"));

    std::fs::write(scripts.join("check.py"), "print('changed')").expect("a script");
    std::fs::write(scripts.join("more.py"), "print('new')").expect("a script");
    assert!(trust("status").contains("Trusted: yes"));

    let new = project.join(".agents/skills/other");
    std::fs::create_dir(&new).expect("a skill");
    std::fs::write(new.join("SKILL.md"), "new").expect("instructions");
    assert!(trust("status").contains("Trusted: no"));
}

/// A version 1 store is read but grants nothing; root-only trust never upgrades
/// silently to content-bound trust.
#[test]
fn a_version_one_store_does_not_grant_trust() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a config");
    let root = project.canonicalize().expect("canonical project");
    let store = serde_json::json!({"version": 1, "trusted_roots": [root.to_string_lossy()]});
    std::fs::write(home.join("trust.json"), store.to_string()).expect("a v1 store");
    let mock = Mock::start(Vec::new());
    let out = harness::command(&project, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not trusted"),
        "{out:?}"
    );
    let unchanged = std::fs::read_to_string(home.join("trust.json")).expect("store");
    assert!(unchanged.contains("trusted_roots"), "{unchanged}");
}

/// Git plumbing can commit a `.servo.json` without writing it in the source
/// working tree; a checkout or reset that writes it is untrusted until granted.
#[test]
fn a_config_written_by_git_checkout_is_not_trusted() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    let root = project.canonicalize().expect("canonical project");
    let git = |args: &[&str], input: Option<&str>| -> String {
        use std::io::Write as _;
        use std::process::Command;
        let mut child = Command::new("git")
            .arg("-C")
            .arg(&project)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Servo Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Servo Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("git starts");
        if let Some(input) = input {
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(input.as_bytes())
                .expect("stdin write");
        }
        let output = child.wait_with_output().expect("git finishes");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    git(&["init", "--quiet", "--initial-branch=main"], None);
    std::fs::write(project.join("README"), "hi\n").expect("readme");
    git(&["add", "README"], None);
    git(&["commit", "--quiet", "-m", "initial"], None);

    let mock = Mock::start(Vec::new());
    let grant = harness::command(&root, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["trust", "grant"])
        .stdin(Stdio::null())
        .output()
        .expect("grant");
    assert_eq!(grant.status.code(), Some(0), "{grant:?}");

    let blob = git(
        &["hash-object", "-w", "--stdin"],
        Some(r#"{"secrets": {}}"#),
    );
    git(
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},.servo.json"),
        ],
        None,
    );
    git(&["commit", "--quiet", "-m", "plant"], None);

    let status = harness::command(&root, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["trust", "status", "--json"])
        .stdin(Stdio::null())
        .output()
        .expect("status");
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).expect("status json");
    assert_eq!(
        value["trusted"], true,
        "source working tree is unchanged: {value}"
    );

    git(&["checkout", "--quiet", "--", ".servo.json"], None);
    let status = harness::command(&root, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["trust", "status", "--json"])
        .stdin(Stdio::null())
        .output()
        .expect("status");
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).expect("status json");
    assert_eq!(
        value["trusted"], false,
        "checkout wrote untrusted content: {value}"
    );

    let run = harness::command(&root, &mock.base_url())
        .env("HOME", &home)
        .env("SERVO_HOME", &home)
        .args(["run", "--json", "hi"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(run.status.code(), Some(2), "{run:?}");
}

/// `servo trust ls` shows each grant, and `revoke <path>` ends one from another folder.
#[test]
fn trust_is_listed_and_revoked_from_anywhere_and_never_by_an_agent() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    work.succeeds(&mock, &["trust", "grant"]);
    let elsewhere = work.project.with_file_name("elsewhere");
    std::fs::create_dir(&elsewhere).expect("a folder");
    let servo = |args: &[&str], agent: bool| {
        let mut command = work.command(&mock);
        command.current_dir(&elsewhere).args(args);
        if agent {
            command.env("SERVO_BASH", "1");
        }
        command.output().expect("servo runs")
    };
    let said = |output: &std::process::Output| String::from_utf8_lossy(&output.stdout).into_owned();

    let listed = servo(&["trust", "ls", "--json"], false);
    let rows: serde_json::Value = serde_json::from_slice(&listed.stdout).expect("json");
    assert_eq!(rows[0]["root"], work.project.to_str().expect("utf8"));
    assert_eq!(rows[0]["status"], "trusted");

    for args in [&["trust", "ls"][..], &["trust", "revoke", "../project"][..]] {
        let refused = servo(args, true);
        assert_eq!(refused.status.code(), Some(2), "{args:?}: {refused:?}");
    }

    let revoked = servo(&["trust", "revoke", "../project"], false);
    assert!(revoked.status.success(), "{revoked:?}");
    assert_eq!(
        said(&servo(&["trust", "ls"], false)),
        "No project is trusted.\n"
    );
    let again = servo(&["trust", "revoke", "../project"], false);
    assert_eq!(again.status.code(), Some(2), "{again:?}");
}

/// What is in force names the layer that set it: the project's file, the
/// environment, or `-c`. A project's gated key waits until the project is trusted.
#[test]
fn a_resolved_listing_says_what_set_each_key_before_and_after_trust() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let (home, project) = project(&scratch);
    std::fs::write(
        project.join(".servo.json"),
        r#"{"bash": {"default_timeout_s": 60}, "mcp": {"servers": {"docs": {"command": "docs"}}}}"#,
    )
    .expect("a project config");
    let mock = Mock::start(Vec::new());
    let servo = |args: &[&str]| {
        let out = harness::command(&project, &mock.base_url())
            .env("HOME", &home)
            .env("SERVO_HOME", &home)
            .env("SERVO_LOG_LEVEL", "warn")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("servo runs");
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).expect("utf8")
    };
    // The file of a key, and whether it waits, in one listing.
    let row = |listing: &str, key: &str| {
        let row = listing
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("a row"))
            .find(|row| row["key"] == key)
            .unwrap_or_else(|| panic!("no {key} in {listing}"));
        (
            row["source"].as_str().expect("a source").to_owned(),
            row["waits_for_trust"].as_bool().expect("a flag"),
        )
    };
    let list = [
        "-c",
        "tui.bash_verbosity=output",
        "config",
        "ls",
        "--resolved",
        "--json",
    ];

    let before = servo(&list);
    let (file, waits) = row(&before, "bash.default_timeout_s");
    assert!(file.ends_with(".servo.json") && !waits, "{before}");
    assert_eq!(row(&before, "tui.bash_verbosity"), ("-c".into(), false));
    assert_eq!(
        row(&before, "logging.level"),
        ("$SERVO_LOG_LEVEL".into(), false)
    );
    assert!(row(&before, "mcp.servers.docs.command").1, "{before}");

    servo(&["trust", "grant"]);
    let after = servo(&list);
    assert!(!row(&after, "mcp.servers.docs.command").1, "{after}");
    let command = servo(&["config", "get", "--resolved", "mcp.servers.docs.command"]);
    assert_eq!(command, "docs\n");
}

use std::path::PathBuf;

use servo_agent_plugin_sdk::{CommandGlob, FileRule, PathGlob, PermissionPattern};

use super::*;
use crate::config::{CommandRule, GuardedFile};
use crate::permissions::Permissions;

fn entry(glob: &str, verdict: PermissionVerdict) -> CommandRule {
    CommandRule {
        glob: CommandGlob::parse(glob).expect("a glob"),
        verdict,
        source: Some("config.json".to_owned()),
        from_project: false,
    }
}

fn place() -> PermissionPlace {
    PermissionPlace {
        dir: PathBuf::from("/work/app"),
        home: Some(PathBuf::from("/home/me")),
        writable: Vec::new(),
        path: Some("/usr/bin:/bin".into()),
        confined: false,
        hosted: BTreeMap::new(),
    }
}

fn config(mode: PermissionMode, commands: Vec<CommandRule>) -> PermissionsConfig {
    PermissionsConfig {
        mode,
        commands,
        ..PermissionsConfig::default()
    }
}

/// Each part as its name, its verdict, and the entry or mode that decided.
fn shown(explanation: &Explanation) -> Vec<(String, PermissionVerdict, String)> {
    explanation
        .parts
        .iter()
        .map(|part| {
            let name = part
                .command
                .clone()
                .or_else(|| part.path.clone())
                .expect("a command or a file");
            let cause = match &part.cause {
                Some(PermissionCause::Entry { entry, .. }) => entry.clone(),
                Some(PermissionCause::Mode { mode, .. }) => mode.as_str().to_owned(),
                Some(PermissionCause::Guard { reason, .. }) => reason.clone(),
                _ => "-".to_owned(),
            };
            (name, part.verdict, cause)
        })
        .collect()
}

fn row(name: &str, verdict: PermissionVerdict, cause: &str) -> (String, PermissionVerdict, String) {
    (name.to_owned(), verdict, cause.to_owned())
}

#[tokio::test]
async fn every_command_is_said_with_what_decides_it() {
    let config = config(
        PermissionMode::All,
        vec![
            entry("cargo publish*", PermissionVerdict::Ask),
            entry("cargo test*", PermissionVerdict::Allow),
        ],
    );

    let found = explain_permissions(
        "cargo test && cargo publish; ls; ls",
        &config,
        None,
        place(),
    )
    .await;

    assert_eq!(found.verdict, PermissionVerdict::Ask);
    assert_eq!(found.unreadable, None);
    assert_eq!(
        shown(&found),
        [
            row("cargo test", PermissionVerdict::Allow, "cargo test*"),
            row("cargo publish", PermissionVerdict::Ask, "cargo publish*"),
            row("ls", PermissionVerdict::Allow, "all"),
        ]
    );
}

#[tokio::test]
async fn the_mode_given_stands_in_for_the_configured_one() {
    let config = config(PermissionMode::All, Vec::new());

    let found = explain_permissions(
        "ls; cargo build",
        &config,
        Some(PermissionMode::Manual),
        place(),
    )
    .await;

    assert_eq!(found.mode, PermissionMode::Manual);
    assert_eq!(found.verdict, PermissionVerdict::Ask);
    let parts = shown(&found);
    assert_eq!(parts[0], row("ls", PermissionVerdict::Allow, "-"));
    assert_eq!(
        parts[1],
        row("cargo build", PermissionVerdict::Ask, "manual")
    );
}

#[tokio::test]
async fn files_are_said_when_a_rule_is_about_them_or_the_line_opens_them() {
    let guarded = |pattern: &str, verdict| GuardedFile {
        rule: FileRule::new(
            PathGlob::parse(pattern).expect("a path glob"),
            PermissionAccess::Write,
            verdict,
        ),
        source: Some("config.json".to_owned()),
    };
    let config = PermissionsConfig {
        files: vec![guarded("/work/app/secrets/**", PermissionVerdict::Deny)],
        ..config(PermissionMode::All, Vec::new())
    };

    let found = explain_permissions("echo a > out.txt", &config, None, place()).await;
    assert_eq!(found.verdict, PermissionVerdict::Allow);
    assert_eq!(
        shown(&found),
        [
            row("echo a", PermissionVerdict::Allow, "all"),
            row("/work/app/out.txt", PermissionVerdict::Allow, "all"),
        ]
    );

    let found = explain_permissions("echo a > secrets/key", &config, None, place()).await;
    assert_eq!(found.verdict, PermissionVerdict::Deny);
    assert_eq!(
        shown(&found)[1],
        row(
            "/work/app/secrets/key",
            PermissionVerdict::Deny,
            "/work/app/secrets/**"
        )
    );
}

#[tokio::test]
async fn a_line_that_cannot_be_read_is_said_where_it_would_be_asked_about() {
    let found = explain_permissions(
        "echo $(",
        &config(PermissionMode::Manual, Vec::new()),
        None,
        place(),
    )
    .await;
    assert!(found.unreadable.is_some());
    assert_eq!(found.verdict, PermissionVerdict::Ask);

    let found = explain_permissions(
        "echo $(",
        &config(PermissionMode::All, Vec::new()),
        None,
        place(),
    )
    .await;
    assert_eq!(found.unreadable, None);
}

fn surroundings() -> Surroundings {
    Surroundings {
        offered: false,
        dir: PathBuf::from("/work/app"),
        checkout: PathBuf::from("/work/app"),
        workspace: PathBuf::from("/work/app"),
        owners: None,
        home: Some(PathBuf::from("/home/me")),
        writable: Vec::new(),
        path: Some("/usr/bin:/bin".into()),
        confined: false,
        hosted: Arc::default(),
        shell: None,
    }
}

/// What the owner allowed for the session decides as an entry does, and has no file.
#[tokio::test]
async fn a_session_is_asked_with_what_was_allowed_in_it() {
    let permissions = Permissions::new(&config(
        PermissionMode::Manual,
        vec![entry("git push", PermissionVerdict::Deny)],
    ));
    permissions
        .remember(&[PermissionPattern::command("npm ci")])
        .expect("it is remembered");
    let check = async |line| check_permissions(line, permissions.policy(), surroundings()).await;

    let line = check("npm ci && make && git push").await;
    assert_eq!(line.verdict, PermissionVerdict::Deny);
    let parts: Vec<_> = line
        .parts
        .iter()
        .map(|part| (part.text.as_str(), part.verdict, part.cause.clone()))
        .collect();
    let source = Some("config.json".to_owned());
    assert_eq!(
        parts,
        [
            (
                "npm ci",
                PermissionVerdict::Allow,
                Some(PermissionCause::entry("npm ci", None))
            ),
            (
                "make",
                PermissionVerdict::Ask,
                Some(PermissionCause::mode(PermissionMode::Manual, None))
            ),
            (
                "git push",
                PermissionVerdict::Deny,
                Some(PermissionCause::entry("git push", source))
            ),
        ]
    );
    assert!(!line.reviewed);
    assert_eq!(line.unreadable, None);

    let hidden = check("$tool now").await;
    assert_eq!(hidden.verdict, PermissionVerdict::Ask);
    assert!(hidden.unreadable.is_some());
}

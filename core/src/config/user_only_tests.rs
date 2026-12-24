//! What a read of only the person's own config takes, and what it leaves alone.

use std::fs;

use super::*;
use crate::trust::project_walks;

const USER: &str =
    r#"{"theme": "light", "tui": {"bash_verbosity": "command"}, "hello": {"mine": 1}}"#;

const OTHERS: [ProjectConfigPolicy; 3] = [
    ProjectConfigPolicy::RequireTrust,
    ProjectConfigPolicy::SkipUntrusted,
    ProjectConfigPolicy::IgnoreUntrusted,
];

fn set(assignment: &str) -> Override {
    Override::parse(assignment).expect("an override")
}

/// A repository whose `.servo.json` is `project`, when it has one, beside a home whose
/// config is `user`, read under [`ProjectConfigPolicy::UserOnly`].
fn workspace(user: &str, project: Option<&str>) -> (tempfile::TempDir, Sources) {
    let dir = tempfile::tempdir().expect("temp dir");
    let (home, repository) = (dir.path().join("home"), dir.path().join("project"));
    fs::create_dir_all(repository.join(".git")).expect("a repository");
    fs::create_dir_all(&home).expect("a home");
    fs::write(home.join("config.json"), user).expect("user config");
    if let Some(project) = project {
        fs::write(repository.join(".servo.json"), project).expect("project config");
    }
    let sources = Sources::new(repository)
        .with_user_config(home.join("config.json"))
        .with_env("SERVO_HOME", home.to_str().expect("utf8"))
        .with_project_config(ProjectConfigPolicy::UserOnly);
    (dir, sources)
}

#[test]
fn a_project_config_that_does_not_parse_is_not_read() {
    let (_dir, sources) = workspace(USER, Some("{ not json"));

    let loaded = LoadedConfig::read(&sources).expect("only the user's config");

    assert_eq!(loaded.tui().theme.name(), "light");
}

/// The keys only a trusted project may set are no reason to ask about trust, and neither
/// is a project that has it: what it sets is still not the person's.
#[test]
fn a_project_config_changes_nothing_and_no_project_is_walked() {
    let project = r#"{"hello": {"mine": 2}, "tui": {"bash_verbosity": "output"}}"#;
    let (dir, sources) = workspace(USER, Some(project));
    let (_alone, without) = workspace(USER, None);
    let expected = LoadedConfig::read(&without).expect("only the user's config");
    for trusted in [false, true] {
        if trusted {
            let content = ProjectContent::resolve(&sources.cwd).expect("content");
            TrustStore::at(dir.path().join("home").join(crate::trust::TRUST_FILE))
                .grant(&content)
                .expect("grant");
        }
        let walked = project_walks(&sources.cwd);

        let read = LoadedConfig::read(&sources).expect("a plain read");
        let reviewed =
            LoadedConfig::read_reviewed(&mut sources.clone()).expect("a read that acts on trust");

        assert_eq!(project_walks(&sources.cwd), walked, "trusted: {trusted}");
        for loaded in [read, reviewed] {
            assert_eq!(loaded.tui(), expected.tui());
            assert_eq!(loaded.sandbox_setup().plugins["hello"]["mine"], 1);
            assert!(loaded.skipped().is_empty(), "it did not look");
        }
    }
}

/// Registering plugins asks the sources they are registered from, and an answer here
/// would cost the walk and could let a project's own content in.
#[test]
fn trust_is_refused_rather_than_decided_until_another_policy_asks() {
    let (_dir, sources) = workspace(USER, None);

    let error = sources.review().expect_err("no trust is decided here");

    assert!(
        error.problem().contains("only the user's config"),
        "{error}"
    );
    assert_eq!(error.project(), None);
    let held = sources.clone().reviewed();
    held.review().expect_err("nor held");
    assert_eq!(project_walks(&sources.cwd), 0);

    let asking = held.with_project_config(ProjectConfigPolicy::RequireTrust);
    assert!(!asking.review().expect("a review").is_trusted());
}

#[test]
fn a_directory_that_is_gone_or_closed_is_not_needed() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_dir, sources) = workspace(USER, Some("{ not json"));
    let closed = sources.cwd.clone();
    let mode = |mode| fs::set_permissions(&closed, fs::Permissions::from_mode(mode)).expect("mode");
    mode(0o000);
    let reads = [closed.clone(), closed.join("gone")].map(|cwd| {
        let mut sources = Sources {
            cwd,
            ..sources.clone()
        };
        let loaded = LoadedConfig::read_reviewed(&mut sources);
        (loaded, sources.review())
    });
    mode(0o755);

    for (loaded, review) in reads {
        assert_eq!(loaded.expect("reads").tui().theme.name(), "light");
        let error = review.expect_err("nothing was decided");
        assert!(
            error.problem().contains("only the user's config"),
            "{error}"
        );
    }
}

#[test]
fn the_environment_and_the_command_line_still_outrank_the_user_file() {
    let (_dir, from_file) = workspace(USER, None);
    let from_env = from_file.clone().with_env("SERVO_THEME", "ansi");
    let from_command_line = from_env.clone().with_overrides(&[
        set("theme=light"),
        set("theme=dark"),
        set("tui.bash_verbosity=output"),
        set("hello.mine=3"),
    ]);
    let read = |sources: &Sources| LoadedConfig::read(sources).expect("reads");

    assert_eq!(read(&from_file).tui().theme.name(), "light");
    assert_eq!(read(&from_env).tui().theme.name(), "ansi");
    let loaded = read(&from_command_line);
    assert_eq!(loaded.tui().theme.name(), "dark");
    assert_eq!(loaded.tui().bash_verbosity, CommandLevel::Output);
    assert_eq!(loaded.sandbox_setup().plugins["hello"]["mine"], 3);
}

#[test]
fn what_the_person_got_wrong_fails_as_it_does_under_every_policy() {
    let (_unparsed, unparsed) = workspace("{ not json", None);
    let (_refused, bad_value) = workspace(r#"{"tui": {"bash_verbosity": "loud"}}"#, None);
    let (_dir, valid) = workspace(USER, None);
    let bad_env = valid.clone().with_env("SERVO_THEME", "nope");
    let bad_override = valid.with_override(set("model.default=5"));
    for sources in [unparsed, bad_value, bad_env, bad_override] {
        let refused = |policy| {
            let sources = sources.clone().with_project_config(policy);
            LoadedConfig::read(&sources).expect_err("a broken config")
        };
        let expected = refused(ProjectConfigPolicy::UserOnly);
        for policy in OTHERS {
            assert_eq!(refused(policy), expected, "{policy:?}");
        }
    }
}

#[test]
fn a_surface_is_set_up_the_same_where_the_project_configures_nothing() {
    let (_dir, sources) = workspace(USER, None);
    let sources = sources
        .with_env("SERVO_THEME", "ansi")
        .with_override(set("hello.theirs=2"));
    let surface = |policy| {
        let sources = sources.clone().with_project_config(policy);
        let loaded = LoadedConfig::read(&sources).expect("reads");
        (loaded.tui(), loaded.sandbox_setup().plugins)
    };
    let expected = surface(ProjectConfigPolicy::UserOnly);
    assert!(expected.1.contains_key("hello"), "{:?}", expected.1);
    for policy in OTHERS {
        assert_eq!(surface(policy), expected, "{policy:?}");
    }
}

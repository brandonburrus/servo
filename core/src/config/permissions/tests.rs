use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    PermissionAccess, PermissionMode, PermissionModeSource, PermissionVerdict,
};

use crate::config::{
    ConfigEdit, ConfigError, ConfigLayerState, LoadedConfig, Override, PermissionsConfig,
    ProjectConfigPolicy, Sources, check_user_settings, diagnose, key_text, load, load_tui_config,
    load_with_report, locate_key, parse_key, parse_value, read_user_config, set_user_key_if,
    unset_user_key_if,
};

/// A checkout whose user file and project files hold these `permissions` blocks,
/// started from its `app/web` folder. A project file is named by its folder, `""`
/// being the root.
struct Checkout {
    dir: tempfile::TempDir,
    sources: Sources,
}

impl Checkout {
    fn new(user: &Value, projects: &[(&str, Value)]) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let cwd = dir.path().join("repo/app/web");
        fs::create_dir_all(dir.path().join("repo/.git")).expect("mkdir");
        fs::create_dir_all(&cwd).expect("mkdir");
        write(
            &dir.path().join("config.json"),
            &json!({
                "model": {"default": "openai/m"},
                "providers": {"openai": {"base_url": "https://a.test/v1", "api_key_env": "K"}},
                "permissions": user,
            }),
        );
        for (folder, permissions) in projects {
            write(
                &dir.path().join("repo").join(folder).join(".servo.json"),
                &json!({ "permissions": permissions }),
            );
        }
        let sources = Sources::new(cwd)
            .with_user_config(dir.path().join("config.json"))
            .with_env("K", "sk-test")
            .with_env(
                "SERVO_HOME",
                dir.path().join("home").to_str().expect("text"),
            );
        Self { dir, sources }
    }

    /// The same started with these `-c key=value`.
    fn with(mut self, overrides: &[&str]) -> Self {
        for item in overrides {
            let item = Override::parse(item).expect("a well-formed override");
            self.sources = self.sources.with_override(item);
        }
        self
    }

    /// The user file as an entry's source spells it.
    fn user(&self) -> String {
        self.dir.path().join("config.json").display().to_string()
    }

    /// The same for the project file in `folder`.
    fn project(&self, folder: &str) -> String {
        let folder = self.dir.path().join("repo").join(folder);
        folder.join(".servo.json").display().to_string()
    }

    fn loaded(&self) -> PermissionsConfig {
        load(&self.sources, None)
            .unwrap_or_else(|error| panic!("{error}"))
            .permissions
    }

    fn refused(&self) -> ConfigError {
        load(&self.sources, None)
            .map(|config| config.permissions)
            .expect_err("this config should not load")
    }
}

fn write(path: &Path, value: &Value) {
    fs::write(path, value.to_string()).expect("write");
}

#[test]
fn the_owner_chooses_a_mode_in_the_user_file() {
    let checkout = Checkout::new(&json!({"mode": "manual"}), &[]);

    let permissions = checkout.loaded();

    assert_eq!(permissions.mode, PermissionMode::Manual);
    assert_eq!(
        permissions.mode_source,
        PermissionModeSource::Config(checkout.user())
    );
    assert_eq!(permissions.project_mode, None);
}

/// What an owner who says nothing of permissions has.
fn unset() -> PermissionsConfig {
    PermissionsConfig {
        mode: PermissionMode::Auto,
        ..PermissionsConfig::default()
    }
}

#[test]
fn only_the_default_mode_gives_way_when_nothing_can_review() {
    let without = |user: Value| {
        let mut permissions = Checkout::new(&user, &[]).loaded();
        permissions.without_reviewer();
        permissions.mode
    };
    assert_eq!(without(json!({})), PermissionMode::All);
    assert_eq!(without(json!({"mode": "auto"})), PermissionMode::Auto);
    assert_eq!(without(json!({"mode": "manual"})), PermissionMode::Manual);
}

/// The two are read apart, and only one of them knows which plugins are on.
#[test]
fn a_mode_that_nobody_set_narrows_nothing() {
    let mut own = unset();
    own.without_reviewer();
    own.narrow(unset());
    assert_eq!(own.mode, PermissionMode::All);
}

#[test]
fn a_config_that_sets_no_permission_reads_as_the_default() {
    for user in [json!({}), json!({"approval": {"headless": "never"}})] {
        assert_eq!(Checkout::new(&user, &[]).loaded(), unset(), "{user}");
    }
}

#[test]
fn a_mode_that_is_none_names_the_ones_there_are() {
    let checkout = Checkout::new(&json!({"mode": "strict"}), &[]);

    let error = checkout.refused();

    assert_eq!(error.source(), Some(checkout.user().as_str()));
    assert_eq!(
        error.problem(),
        r#"permissions.mode is "strict", which is not a permission mode"#
    );
    assert_eq!(error.hint(), "use all, auto, or manual");
}

/// Each command entry as its glob, its verdict, and the file it came from.
fn commands(permissions: &PermissionsConfig) -> Vec<(&str, PermissionVerdict, &str)> {
    permissions
        .commands
        .iter()
        .map(|rule| {
            (
                rule.glob.as_str(),
                rule.verdict,
                rule.source.as_deref().expect("a source"),
            )
        })
        .collect()
}

#[test]
fn each_command_entry_is_kept_with_its_verdict_and_file() {
    let checkout = Checkout::new(
        &json!({"commands": {"cargo test": "allow", "git push": "ask", "rm": "deny"}}),
        &[],
    );
    let user = checkout.user();

    assert_eq!(
        commands(&checkout.loaded()),
        [
            ("cargo test", PermissionVerdict::Allow, user.as_str()),
            ("git push", PermissionVerdict::Ask, user.as_str()),
            ("rm", PermissionVerdict::Deny, user.as_str()),
        ]
    );
}

#[test]
fn a_command_entry_that_cannot_be_read_names_its_whole_key() {
    for (glob, value, key, wanted) in [
        (
            "git push",
            json!("maybe"),
            r#"permissions.commands."git push""#,
            "allow, ask, or deny",
        ),
        (
            "rm",
            json!(true),
            "permissions.commands.rm",
            "a string is expected",
        ),
        (
            "./x.sh",
            json!(["ask"]),
            r#"permissions.commands."./x.sh""#,
            "a string is expected",
        ),
        (
            " ",
            json!("ask"),
            r#"permissions.commands." ""#,
            "a command glob cannot be empty",
        ),
        (
            "ls\nrm",
            json!("ask"),
            r#"permissions.commands."ls\nrm""#,
            "one line of plain text",
        ),
    ] {
        let checkout = Checkout::new(&json!({"commands": {glob: value}}), &[]);

        let error = checkout.refused();

        assert_eq!(error.source(), Some(checkout.user().as_str()), "{error}");
        assert!(
            error.problem().contains(&format!("{key} ")),
            "{key}: {error}"
        );
        assert!(error.problem().contains(wanted), "{wanted}: {error}");
    }
}

/// Each file entry as its glob, the access it covers, its verdict, and the file
/// it came from.
fn files(
    permissions: &PermissionsConfig,
) -> Vec<(&str, PermissionAccess, PermissionVerdict, &str)> {
    permissions
        .files
        .iter()
        .map(|file| {
            (
                file.rule.pattern.as_str(),
                file.rule.access,
                file.rule.verdict,
                file.source.as_deref().expect("a source"),
            )
        })
        .collect()
}

#[test]
fn a_plain_value_for_a_file_glob_covers_writing() {
    let checkout = Checkout::new(&json!({"files": {"migrations/**": "ask"}}), &[]);
    let user = checkout.user();

    assert_eq!(
        files(&checkout.loaded()),
        [(
            "migrations/**",
            PermissionAccess::Write,
            PermissionVerdict::Ask,
            user.as_str()
        )]
    );
}

#[test]
fn an_object_for_a_file_glob_makes_an_entry_for_each_access_it_names() {
    let checkout = Checkout::new(
        &json!({"files": {
            "**/*.pem": {"read": "deny", "write": "ask"},
            "docs": {"write": "allow"},
            "~/.config/x": {"read": "ask"},
        }}),
        &[],
    );
    let user = checkout.user();
    let user = user.as_str();

    use PermissionAccess::{Read, Write};
    use PermissionVerdict::{Allow, Ask, Deny};
    assert_eq!(
        files(&checkout.loaded()),
        [
            ("**/*.pem", Read, Deny, user),
            ("**/*.pem", Write, Ask, user),
            ("docs", Write, Allow, user),
            ("~/.config/x", Read, Ask, user),
        ]
    );
}

#[test]
fn a_file_entry_that_cannot_be_read_names_its_whole_key() {
    let pem = r#"permissions.files."*.pem""#;
    for (glob, value, key, wanted) in [
        (
            "a b.sql",
            json!("maybe"),
            r#"permissions.files."a b.sql""#.to_owned(),
            "allow, ask, or deny",
        ),
        (
            "keys",
            json!({"read": "never"}),
            "permissions.files.keys.read".to_owned(),
            "allow, ask, or deny",
        ),
        ("*.pem", json!({}), pem.to_owned(), "neither read nor write"),
        (
            "*.pem",
            json!({"read": "deny", "delete": "deny"}),
            format!("{pem}.delete"),
            "does not read",
        ),
        (
            "*.pem",
            json!({"read": 1}),
            format!("{pem}.read"),
            "a string is expected",
        ),
        (
            "*.pem",
            json!(1),
            pem.to_owned(),
            "a string or an object is expected",
        ),
        (
            "../x",
            json!("ask"),
            r#"permissions.files."../x""#.to_owned(),
            "cannot hold ..",
        ),
        (
            "",
            json!("ask"),
            "permissions.files.\"\"".to_owned(),
            "a file glob cannot be empty",
        ),
    ] {
        let checkout = Checkout::new(&json!({"files": {glob: value}}), &[]);

        let error = checkout.refused();

        assert_eq!(error.source(), Some(checkout.user().as_str()), "{error}");
        assert!(error.problem().contains(&key), "{key}: {error}");
        assert!(error.problem().contains(wanted), "{wanted}: {error}");
    }
}

/// A plain merge would let the nearer file's verdict replace the other, and
/// whichever way round they stand, both have to be there for the strictest to win.
#[test]
fn a_projects_entry_stands_beside_the_owners_for_the_same_glob() {
    for (owner, project) in [("deny", "ask"), ("ask", "deny")] {
        let checkout = Checkout::new(
            &json!({"commands": {"rm": owner}, "files": {"db": owner}}),
            &[(
                "",
                json!({"commands": {"rm": project}, "files": {"db": project}}),
            )],
        );
        let (user, root) = (checkout.user(), checkout.project(""));
        let read = |verdict| PermissionVerdict::parse(verdict).expect("a verdict");

        let permissions = checkout.loaded();

        assert_eq!(
            commands(&permissions),
            [
                ("rm", read(owner), user.as_str()),
                ("rm", read(project), root.as_str()),
            ]
        );
        assert_eq!(
            files(&permissions),
            [
                ("db", PermissionAccess::Write, read(owner), user.as_str()),
                ("db", PermissionAccess::Write, read(project), root.as_str()),
            ]
        );
    }
}

#[test]
fn every_project_file_keeps_its_own_entries() {
    let checkout = Checkout::new(
        &json!({"commands": {"rm": "ask"}}),
        &[
            ("", json!({"commands": {"rm": "ask"}})),
            (
                "app/web",
                json!({"commands": {"rm": "deny"}, "files": {"x": {"read": "ask"}}}),
            ),
        ],
    );
    let (user, root, nested) = (
        checkout.user(),
        checkout.project(""),
        checkout.project("app/web"),
    );

    let permissions = checkout.loaded();

    assert_eq!(
        commands(&permissions),
        [
            ("rm", PermissionVerdict::Ask, user.as_str()),
            ("rm", PermissionVerdict::Ask, root.as_str()),
            ("rm", PermissionVerdict::Deny, nested.as_str()),
        ]
    );
    assert_eq!(
        files(&permissions),
        [(
            "x",
            PermissionAccess::Read,
            PermissionVerdict::Ask,
            nested.as_str()
        )]
    );
}

#[test]
fn a_projects_stricter_mode_is_the_one_in_force() {
    for user in [json!({}), json!({"mode": "all"})] {
        let checkout = Checkout::new(&user, &[("app/web", json!({"mode": "manual"}))]);
        let project = checkout.project("app/web");

        let permissions = checkout.loaded();

        assert_eq!(permissions.mode, PermissionMode::Manual, "{user}");
        assert_eq!(
            permissions.mode_source,
            PermissionModeSource::Config(project.clone())
        );
        assert_eq!(
            permissions.project_mode,
            Some((PermissionMode::Manual, project))
        );
    }
}

#[test]
fn a_project_that_asks_for_the_mode_in_force_does_not_become_its_source() {
    let checkout = Checkout::new(
        &json!({"mode": "manual"}),
        &[
            ("", json!({"mode": "manual"})),
            ("app/web", json!({"mode": "manual"})),
        ],
    );

    let permissions = checkout.loaded();

    assert_eq!(
        permissions.mode_source,
        PermissionModeSource::Config(checkout.user())
    );
    assert_eq!(
        permissions.project_mode,
        Some((PermissionMode::Manual, checkout.project(""))),
        "the first file that asks for it is the one named"
    );

    let own = json!({"mode": "all"});
    let loose = Checkout::new(&own, &[("", own.clone())]);
    let permissions = loose.loaded();
    assert_eq!(
        permissions.project_mode,
        Some((PermissionMode::All, loose.project("")))
    );
    // A project cannot turn off the reviews of an owner who set no mode.
    let error = Checkout::new(&json!({}), &[("", own)]).refused();
    assert!(error.problem().contains("looser than auto"), "{error}");
}

#[test]
fn the_command_line_replaces_the_owners_entries_and_not_a_projects() {
    let checkout = Checkout::new(
        &json!({
            "commands": {"git push": "deny", "rm": "deny"},
            "files": {"keys": {"read": "deny", "write": "deny"}},
        }),
        &[(
            "",
            json!({"commands": {"git push": "ask"}, "files": {"keys": "ask"}}),
        )],
    )
    .with(&[
        r#"permissions.commands."git push"=allow"#,
        "permissions.files.keys.read=allow",
    ]);
    let (user, root) = (checkout.user(), checkout.project(""));

    let permissions = checkout.loaded();

    assert_eq!(
        commands(&permissions),
        [
            ("git push", PermissionVerdict::Allow, "-c"),
            ("rm", PermissionVerdict::Deny, user.as_str()),
            ("git push", PermissionVerdict::Ask, root.as_str()),
        ]
    );
    assert_eq!(
        files(&permissions),
        [
            (
                "keys",
                PermissionAccess::Read,
                PermissionVerdict::Allow,
                "-c"
            ),
            (
                "keys",
                PermissionAccess::Write,
                PermissionVerdict::Deny,
                user.as_str()
            ),
            (
                "keys",
                PermissionAccess::Write,
                PermissionVerdict::Ask,
                root.as_str()
            ),
        ]
    );
}

#[test]
fn a_mode_on_the_command_line_wins_over_a_projects_which_is_still_named() {
    let checkout = Checkout::new(
        &json!({"mode": "manual"}),
        &[("", json!({"mode": "manual"}))],
    )
    .with(&["permissions.mode=all"]);

    let permissions = checkout.loaded();

    assert_eq!(permissions.mode, PermissionMode::All);
    assert_eq!(
        permissions.mode_source,
        PermissionModeSource::Config("-c".to_owned())
    );
    assert_eq!(
        permissions.project_mode,
        Some((PermissionMode::Manual, checkout.project("")))
    );
}

#[test]
fn the_read_only_list_is_on_until_the_owner_or_a_project_turns_it_off() {
    let off = json!({"read_only_commands": false});
    let on = json!({"read_only_commands": true});
    let read = |checkout: Checkout| checkout.loaded().read_only_commands;

    assert!(read(Checkout::new(&json!({}), &[])));
    assert!(read(Checkout::new(&on, &[("", on.clone())])));
    assert!(!read(Checkout::new(&off, &[])));
    assert!(!read(Checkout::new(
        &on,
        &[("", off.clone()), ("app", json!({}))]
    )));
    assert!(
        read(
            Checkout::new(&off, &[("", off.clone())])
                .with(&["permissions.read_only_commands=true"])
        ),
        "the command line is the owner's last word"
    );
}

#[test]
fn a_command_line_value_that_cannot_be_read_is_refused_as_the_command_lines() {
    for item in [
        "permissions.mode=strict",
        "permissions.commands.rm=maybe",
        r#"permissions.files."../x"=ask"#,
        "permissions.files.x={}",
        "permissions.read_only_commands=soon",
    ] {
        let error = Checkout::new(&json!({}), &[]).with(&[item]).refused();

        assert_eq!(error.source(), Some("-c"), "{item}: {error}");
    }
}

/// What a project may not write over what the owner has, and the key and words
/// the refusal must hold.
fn loosened() -> Vec<(Value, Value, &'static str, &'static str)> {
    vec![
        (
            json!({"commands": {"cargo test": "allow"}}),
            json!({"commands": {"cargo test": "allow"}}),
            r#"permissions.commands."cargo test""#,
            "to allow, which only user config may do",
        ),
        (
            json!({}),
            json!({"files": {"src/**": "allow"}}),
            "permissions.files.src/**",
            "to allow, which only user config may do",
        ),
        (
            json!({}),
            json!({"files": {"src/**": {"read": "allow", "write": "deny"}}}),
            "permissions.files.src/**.read",
            "to allow, which only user config may do",
        ),
        (
            json!({"mode": "manual"}),
            json!({"mode": "all"}),
            "permissions.mode",
            "to all, which is looser than manual",
        ),
        (
            json!({"read_only_commands": false}),
            json!({"read_only_commands": true}),
            "permissions.read_only_commands",
            "to true, which turns on a list that is off",
        ),
    ]
}

#[test]
fn a_project_that_loosens_a_permission_is_refused_with_its_file_and_key() {
    for (user, project, key, wanted) in loosened() {
        let checkout = Checkout::new(&user, &[("app/web", project)]);

        let error = checkout.refused();

        assert_eq!(error.source(), Some(checkout.project("app/web").as_str()));
        assert_eq!(error.problem(), format!("sets {key} {wanted}"));
        assert!(
            error.hint().contains(key) && error.hint().contains("~/.servo/config.json"),
            "{error}"
        );
    }
}

#[test]
fn a_nested_project_file_may_not_loosen_what_the_one_above_it_tightened() {
    let checkout = Checkout::new(
        &json!({}),
        &[
            ("", json!({"mode": "manual", "read_only_commands": false})),
            ("app/web", json!({"mode": "all"})),
        ],
    );
    let error = checkout.refused();
    assert_eq!(error.source(), Some(checkout.project("app/web").as_str()));
    assert!(error.problem().contains("looser than manual"), "{error}");

    let checkout = Checkout::new(
        &json!({}),
        &[
            ("", json!({"read_only_commands": false})),
            ("app", json!({"read_only_commands": true})),
        ],
    );
    let error = checkout.refused();
    assert_eq!(error.source(), Some(checkout.project("app").as_str()));
}

#[test]
fn a_project_value_that_cannot_be_read_names_the_projects_file() {
    let checkout = Checkout::new(
        &json!({}),
        &[("", json!({"commands": {"git push": "maybe"}}))],
    );

    let error = checkout.refused();

    assert_eq!(error.source(), Some(checkout.project("").as_str()));
    assert!(
        error
            .problem()
            .contains(r#"permissions.commands."git push""#),
        "{error}"
    );
}

#[test]
fn a_project_still_may_not_answer_for_an_absent_owner() {
    let checkout = Checkout::new(
        &json!({}),
        &[(
            "",
            json!({"mode": "manual", "approval": {"headless": "always"}}),
        )],
    );

    assert_eq!(
        checkout.refused().problem(),
        "sets permissions.approval, which only user config may set"
    );
}

/// Doctor says what a start would say, and judges the rest without the file.
#[test]
fn a_diagnosis_refuses_what_a_load_refuses_and_leaves_that_file_out() {
    for (user, project, key, _) in loosened() {
        let checkout = Checkout::new(&user, &[("", project)]);

        let diagnosis = diagnose(&mut checkout.sources.clone());

        assert_eq!(diagnosis.errors, [checkout.refused()], "{key}");
        let layer = diagnosis.layers.last().expect("the project's layer");
        assert!(
            matches!(&layer.state, ConfigLayerState::Invalid { problem, .. } if problem.contains(key)),
            "{key}: {:?}",
            layer.state
        );
    }
}

#[test]
fn every_loader_refuses_an_unreadable_entry_alike() {
    for user in [
        json!({"mode": "strict"}),
        json!({"commands": {"git push": "maybe"}}),
        json!({"files": {"x": {}}}),
    ] {
        let checkout = Checkout::new(&user, &[("", json!({"mode": "manual"}))]);
        let error = checkout.refused();

        assert_eq!(load_tui_config(&checkout.sources).unwrap_err(), error);
        assert_eq!(
            LoadedConfig::read(&checkout.sources)
                .map(|_| ())
                .unwrap_err(),
            error
        );
        assert_eq!(diagnose(&mut checkout.sources.clone()).errors, [error]);
    }
}

#[test]
fn a_diagnosis_reports_the_permissions_a_session_would_start_with() {
    let checkout = Checkout::new(
        &json!({"files": {"db/**": "ask"}, "commands": {"rm": "deny"}}),
        &[("", json!({"mode": "manual", "commands": {"rm": "ask"}}))],
    )
    .with(&["permissions.commands.ls=allow"]);

    let settings = diagnose(&mut checkout.sources.clone())
        .settings
        .expect("settings");

    assert_eq!(settings.permissions, checkout.loaded());
    assert_eq!(settings.permissions.mode, PermissionMode::Manual);
    assert_eq!(settings.permissions.files.len(), 1);
}

/// A project can only tighten, so what it says holds before anyone trusts it, and
/// also when its other settings are held back for want of trust.
#[test]
fn an_untrusted_project_still_restricts() {
    let mut checkout = Checkout::new(&json!({"commands": {"rm": "allow"}}), &[]);
    write(
        &checkout.dir.path().join("repo/.servo.json"),
        &json!({
            "hello": {"mine": 1},
            "permissions": {"mode": "manual", "commands": {"rm": "deny"}},
        }),
    );
    let restricted = |permissions: &PermissionsConfig| {
        assert_eq!(permissions.mode, PermissionMode::Manual);
        assert_eq!(permissions.commands.len(), 2);
        assert_eq!(permissions.commands[1].verdict, PermissionVerdict::Deny);
    };

    assert!(
        checkout.refused().trust_gate().is_some(),
        "only the plugin's block waits for trust"
    );
    checkout.sources = checkout
        .sources
        .with_project_config(ProjectConfigPolicy::SkipUntrusted);
    let (config, skipped) = load_with_report(&checkout.sources, None).expect("loads");
    assert_eq!(skipped[0].keys(), ["hello.mine"]);
    restricted(&config.permissions);
    let settings = diagnose(&mut checkout.sources.clone())
        .settings
        .expect("settings");
    restricted(&settings.permissions);
}

#[test]
fn a_project_whose_config_is_ignored_whole_restricts_nothing() {
    let mut checkout = Checkout::new(
        &json!({}),
        &[(
            "",
            json!({"mode": "manual", "commands": {"rm": "deny"}, "read_only_commands": false}),
        )],
    );
    checkout.sources = checkout
        .sources
        .with_project_config(ProjectConfigPolicy::IgnoreUntrusted);

    let (config, skipped) = load_with_report(&checkout.sources, None).expect("loads");

    assert_eq!(config.permissions, unset());
    assert_eq!(
        skipped[0].keys(),
        [
            "permissions.commands.rm",
            "permissions.mode",
            "permissions.read_only_commands"
        ]
    );
    let settings = diagnose(&mut checkout.sources.clone())
        .settings
        .expect("settings");
    assert_eq!(settings.permissions, unset());
}

#[test]
fn the_old_list_of_rules_is_refused_with_what_replaced_it() {
    let checkout = Checkout::new(&json!({"rules": []}), &[]);
    let hint = r#"write each command as a key of permissions.commands, for example "permissions": { "commands": { "git push": "ask" } }"#;

    let error = checkout.refused();

    assert!(error.problem().contains("permissions.rules"), "{error}");
    assert_eq!(error.hint(), hint);
    let key = parse_key("permissions.rules").expect("a key");
    assert_eq!(locate_key(&key).unwrap_err().hint(), hint);
}

/// Set `key` as `servo config set` and the terminal's "always" do: checked as the
/// whole file the edit leaves.
fn set(checkout: &Checkout, key: &str, value: &str) -> Result<ConfigEdit, ConfigError> {
    let key = parse_key(key).expect("a well-formed key");
    locate_key(&key)?;
    let file = checkout.dir.path().join("config.json");
    set_user_key_if(&checkout.sources, &key, &parse_value(value), |candidate| {
        check_user_settings(&checkout.sources, &file, candidate).map(|_| ())
    })
}

const GLOBS: [&str; 6] = [
    "git push",
    "./scripts/build.sh --out=a.b",
    "npm run *",
    r#"echo "a.b" [x]"#,
    r"printf \n",
    "rm",
];

/// The exact shape an "always" answer is written in: the glob as a JSON string
/// after `permissions.commands.`.
#[test]
fn an_allow_entry_is_written_read_listed_and_removed_whatever_its_glob_holds() {
    for glob in GLOBS {
        let checkout = Checkout::new(&json!({}), &[]);
        let quoted = format!("permissions.commands.{}", Value::String(glob.to_owned()));

        assert!(set(&checkout, &quoted, "allow").expect(glob).changed);

        let user = checkout.user();
        assert_eq!(
            commands(&checkout.loaded()),
            [(glob, PermissionVerdict::Allow, user.as_str())]
        );
        let key = parse_key(&quoted).expect("a key");
        let file = read_user_config(&checkout.sources).expect("reads");
        assert_eq!(file.get(&key), Some(&json!("allow")), "{glob}");
        let listed = file
            .entries()
            .into_iter()
            .map(|(key, _)| key_text(&key))
            .find(|key| key.starts_with("permissions."))
            .expect("listed");
        assert_eq!(parse_key(&listed), Ok(key.clone()), "{listed}");

        let edit = unset_user_key_if(&checkout.sources, &key, |_| Ok::<(), ConfigError>(()));
        assert!(edit.expect("removes").changed);
        assert_eq!(commands(&checkout.loaded()), []);
    }
}

#[test]
fn writing_an_entry_keeps_the_files_comments() {
    let checkout = Checkout::new(&json!({}), &[]);
    let file = checkout.dir.path().join("config.json");
    fs::write(
        &file,
        "{\n  \"permissions\": {\n    \"commands\": {\n      // never by hand\n      \"rm\": \"deny\", // really\n    },\n  },\n}\n",
    )
    .expect("write");

    set(&checkout, r#"permissions.commands."cargo test""#, "allow").expect("writes");

    assert_eq!(
        fs::read_to_string(&file).expect("reads"),
        "{\n  \"permissions\": {\n    \"commands\": {\n      // never by hand\n      \"rm\": \"deny\", // really\n      \"cargo test\": \"allow\",\n    },\n  },\n}\n"
    );
}

#[test]
fn a_file_entry_is_written_whole_or_one_access_at_a_time() {
    let checkout = Checkout::new(&json!({}), &[]);
    set(&checkout, r#"permissions.files."**/*.pem".read"#, "deny").expect("writes");
    set(&checkout, r#"permissions.files."**/*.pem".write"#, "ask").expect("writes");
    set(&checkout, r#"permissions.files."db/**""#, "ask").expect("writes");
    set(&checkout, "permissions.files.keys", r#"{"read": "ask"}"#).expect("writes");
    set(&checkout, "permissions.mode", "manual").expect("writes");
    set(&checkout, "permissions.read_only_commands", "false").expect("writes");

    let permissions = checkout.loaded();

    let user = checkout.user();
    let user = user.as_str();
    use PermissionAccess::{Read, Write};
    use PermissionVerdict::{Ask, Deny};
    assert_eq!(
        files(&permissions),
        [
            ("**/*.pem", Read, Deny, user),
            ("**/*.pem", Write, Ask, user),
            ("db/**", Write, Ask, user),
            ("keys", Read, Ask, user),
        ]
    );
    assert_eq!(permissions.mode, PermissionMode::Manual);
    assert!(!permissions.read_only_commands);
}

#[test]
fn a_value_a_load_would_refuse_is_not_written() {
    for (key, value) in [
        ("permissions.mode", "strict"),
        (r#"permissions.commands."git push""#, "maybe"),
        (r#"permissions.commands."git push""#, "true"),
        (r#"permissions.commands." ""#, "ask"),
        (r#"permissions.commands."git push".read"#, "ask"),
        (r#"permissions.files."../up""#, "ask"),
        (r#"permissions.files."db/**""#, "{}"),
        (r#"permissions.files."db/**".delete"#, "deny"),
        ("permissions.read_only_commands", "maybe"),
        ("permissions.rules", "[]"),
    ] {
        let checkout = Checkout::new(&json!({}), &[]);
        let file = checkout.dir.path().join("config.json");
        let before = fs::read_to_string(&file).expect("reads");

        set(&checkout, key, value).expect_err(key);

        assert_eq!(fs::read_to_string(&file).expect("reads"), before, "{key}");
    }
}

#[test]
fn a_config_is_narrowed_by_what_another_asks_and_refuses_and_by_nothing_it_allows() {
    let user = json!({"commands": {"rm": "deny"}});
    let mut own = Checkout::new(&user, &[]).loaded();
    let other = Checkout::new(
        &user,
        &[(
            "",
            json!({
                "mode": "manual",
                "commands": {"git push": "ask"},
                "files": {"secrets/**": {"read": "deny"}},
                "read_only_commands": false,
                "auto": {"flag": ["anything about billing"]},
            }),
        )],
    );
    own.narrow(other.loaded());
    let commands: Vec<_> = own.commands.iter().map(|rule| rule.glob.as_str()).collect();
    assert_eq!(commands, ["rm", "rm", "git push"], "one for each file");
    assert_eq!(own.files.len(), 1);
    assert_eq!(own.auto.flag.len(), 1);
    assert!(!own.read_only_commands);
    let file = other.project("");
    assert_eq!(own.mode, PermissionMode::Manual);
    assert_eq!(own.mode_source, PermissionModeSource::Config(file.clone()));
    assert_eq!(own.project_mode, Some((PermissionMode::Manual, file)));

    let narrowed = own.clone();
    own.narrow(own.clone());
    assert_eq!(own, narrowed, "nothing is said twice");
    let allows = json!({"commands": {"*": "allow"}, "files": {"**": {"read": "allow"}}});
    own.narrow(Checkout::new(&allows, &[]).loaded());
    assert_eq!(own, narrowed);
}

use super::*;

const USER: &str = "/home/me/.servo/config.json";
const ROOT: &str = "/repo/.servo.json";
const NEARER: &str = "/repo/crate/.servo.json";

fn config(layers: &[(ConfigScope, &str, serde_json::Value)]) -> PluginConfig {
    let layers: Vec<SettingsLayer> = layers
        .iter()
        .map(|(scope, file, settings)| {
            SettingsLayer::new(*scope, *file, settings.as_object().unwrap().clone())
        })
        .collect();
    PluginConfig::default().with_extension(layers)
}

fn auto(on: bool) -> serde_json::Value {
    serde_json::json!({ "auto": on })
}

#[test]
fn a_change_takes_effect_at_once() {
    let setting = AutoSetting::new(false, &config(&[]));
    assert!(!setting.is_on());

    assert_eq!(
        setting.wrote(ConfigScope::Project, Path::new(ROOT), true),
        None
    );
    assert!(setting.is_on());
    assert_eq!(
        setting.wrote(ConfigScope::Project, Path::new(ROOT), false),
        None
    );
    assert!(!setting.is_on());
}

/// The user's file is under the project's, so what the project says stands and the
/// person is told which file that was.
#[test]
fn a_project_file_outranks_the_users() {
    let setting = AutoSetting::new(false, &config(&[(ConfigScope::Project, ROOT, auto(false))]));

    let winner = setting.wrote(ConfigScope::User, Path::new(USER), true);

    assert_eq!(winner.as_deref(), Some(ROOT));
    assert!(!setting.is_on());
    assert_eq!(
        setting.wrote(ConfigScope::User, Path::new(USER), false),
        None,
        "they agree, so there is nothing to say"
    );
}

#[test]
fn a_nearer_project_file_outranks_the_roots() {
    let setting = AutoSetting::new(
        true,
        &config(&[
            (ConfigScope::User, USER, auto(false)),
            (ConfigScope::Project, NEARER, auto(true)),
        ]),
    );

    let winner = setting.wrote(ConfigScope::Project, Path::new(ROOT), false);

    assert_eq!(winner.as_deref(), Some(NEARER));
    assert!(setting.is_on());
}

/// A file that has a `compaction` block and does not mention `auto` decides nothing.
#[test]
fn a_file_that_says_nothing_about_it_outranks_nothing() {
    let quiet = serde_json::json!({ "strategy": "full_window" });
    let setting = AutoSetting::new(false, &config(&[(ConfigScope::Project, ROOT, quiet)]));

    assert_eq!(
        setting.wrote(ConfigScope::User, Path::new(USER), true),
        None
    );
    assert!(setting.is_on());
}

#[test]
fn the_command_line_outranks_every_file_for_this_run() {
    let with = |on: bool, said: serde_json::Value| {
        AutoSetting::new(
            on,
            &config(&[
                (ConfigScope::User, USER, auto(false)),
                (ConfigScope::User, "-c", said),
            ]),
        )
    };
    for on in [true, false] {
        let setting = with(on, auto(on));

        let winner = setting.wrote(ConfigScope::Project, Path::new(ROOT), !on);

        assert_eq!(winner.as_deref(), Some("the command line"));
        assert_eq!(setting.is_on(), on);
    }

    let quiet = with(false, serde_json::json!({ "strategy": "full_window" }));
    assert_eq!(
        quiet.wrote(ConfigScope::Project, Path::new(ROOT), true),
        None,
        "it says nothing about this setting"
    );
    assert!(quiet.is_on());
}

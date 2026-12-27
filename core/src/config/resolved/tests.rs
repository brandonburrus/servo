use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;
use crate::config::{Override, ProjectConfigPolicy, Sources};
use crate::trust::{ProjectContent, TrustStore};

const RULES: &[LayerRule] = &[
    LayerRule::NearestWhole(&["mcp", "servers"]),
    LayerRule::Together(&["hooks", "handlers"]),
];

/// A repository with a user config beside it, and a folder in it to stand in.
struct Place {
    dir: tempfile::TempDir,
    sources: Sources,
}

impl Place {
    fn new(user: &Value) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::create_dir_all(dir.path().join("home")).unwrap();
        fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
        fs::create_dir_all(dir.path().join("repo/app")).unwrap();
        let user_file = dir.path().join("home/config.json");
        fs::write(&user_file, user.to_string()).unwrap();
        let sources = Sources::new(dir.path().join("repo/app"))
            .with_user_config(&user_file)
            .with_env("SERVO_HOME", &dir.path().join("home").to_string_lossy())
            .with_project_config(ProjectConfigPolicy::SkipUntrusted);
        Self { dir, sources }
    }

    fn project(&self, folder: &str, config: &Value) -> &Self {
        let file = self.dir.path().join(folder).join(".servo.json");
        fs::write(file, config.to_string()).unwrap();
        self
    }

    fn trust(&self) -> &Self {
        let content = ProjectContent::resolve(&self.sources.cwd).expect("content");
        TrustStore::for_env(&self.sources.env)
            .expect("store")
            .grant(&content)
            .expect("grant");
        self
    }

    fn env(mut self, name: &str, value: &str) -> Self {
        self.sources = self.sources.with_env(name, value);
        self
    }

    fn over(mut self, text: &str) -> Self {
        self.sources = self.sources.with_override(Override::parse(text).unwrap());
        self
    }

    fn settings(&self) -> Vec<ResolvedSetting> {
        LoadedConfig::read(&self.sources)
            .expect("reads")
            .resolved_settings(RULES)
    }

    /// Each setting as `key = value (source)`, the files named from the temp folder.
    fn lines(&self) -> Vec<String> {
        let root = format!("{}/", self.dir.path().display());
        let line = |setting: ResolvedSetting| {
            format!(
                "{} = {} ({}{})",
                keys::display(&setting.key),
                setting.value,
                setting.source.replace(&root, ""),
                if setting.waits_for_trust {
                    ", waits"
                } else {
                    ""
                }
            )
        };
        self.settings().into_iter().map(line).collect()
    }
}

#[test]
fn a_nearer_file_and_then_the_command_line_stand_over_the_user_file() {
    let place = Place::new(&json!({
        "bash": {"default_timeout_s": 60, "max_timeout_s": 600, "inline_output_lines": 100},
        "model": {},
    }))
    .over("bash.max_timeout_s=900");
    place
        .project("repo", &json!({"bash": {"default_timeout_s": 50}}))
        .project("repo/app", &json!({"bash": {"default_timeout_s": 40}}));
    assert_eq!(
        place.lines(),
        [
            "bash.default_timeout_s = 40 (repo/app/.servo.json)",
            "bash.inline_output_lines = 100 (home/config.json)",
            "bash.max_timeout_s = 900 (-c)",
            "model = {} (home/config.json)",
        ]
    );
}

#[test]
fn a_variable_stands_over_the_files_and_yields_to_the_command_line() {
    let user = json!({
        "logging": {"level": "warn"},
        "model": {"default": "a/one"},
        "providers": {
            "a": {"base_url": "https://a.example", "api_key_secret": "team/a"},
            "b": {"base_url": "https://b.example", "api_key_env": "B_KEY"},
        },
        "theme": "dark",
    });
    let with_env = || {
        Place::new(&user)
            .env("SERVO_MODEL", "b/two")
            .env("SERVO_BASE_URL", "https://proxy.example")
            .env("SERVO_API_KEY_ENV", "PROXY_KEY")
            .env("SERVO_LOG_LEVEL", "debug")
            .env("SERVO_THEME", "light")
    };
    assert_eq!(
        with_env().lines(),
        [
            "logging.level = \"debug\" ($SERVO_LOG_LEVEL)",
            "model.default = \"b/two\" ($SERVO_MODEL)",
            "providers.a.api_key_secret = \"team/a\" (home/config.json)",
            "providers.a.base_url = \"https://a.example\" (home/config.json)",
            "providers.b.api_key_env = \"PROXY_KEY\" ($SERVO_API_KEY_ENV)",
            "providers.b.base_url = \"https://proxy.example\" ($SERVO_BASE_URL)",
            "theme = \"light\" ($SERVO_THEME)",
        ]
    );
    let over = with_env()
        .over("model.default=a/one")
        .over("providers.a.base_url=https://over.example")
        .over("logging.level=error")
        .over("theme=dark");
    assert_eq!(
        over.lines(),
        [
            "logging.level = \"error\" (-c)",
            "model.default = \"a/one\" (-c)",
            // The variable names the key in place of the secret.
            "providers.a.api_key_env = \"PROXY_KEY\" ($SERVO_API_KEY_ENV)",
            "providers.a.base_url = \"https://over.example\" (-c)",
            "providers.b.api_key_env = \"B_KEY\" (home/config.json)",
            "providers.b.base_url = \"https://b.example\" (home/config.json)",
            "theme = \"dark\" (-c)",
        ]
    );
}

#[test]
fn a_variable_for_the_endpoint_is_nowhere_while_no_model_resolves() {
    let place = Place::new(&json!({})).env("SERVO_BASE_URL", "https://proxy.example");
    assert!(place.lines().is_empty(), "{:?}", place.lines());
}

#[test]
fn what_an_untrusted_project_sets_waits_beside_the_value_in_force() {
    let place = Place::new(&json!({"skills": {"dirs": ["mine"]}}));
    place.project(
        "repo",
        &json!({"skills": {"dirs": ["theirs"]}, "bash": {"max_timeout_s": 130}}),
    );
    assert_eq!(
        place.lines(),
        [
            "bash.max_timeout_s = 130 (repo/.servo.json)",
            "skills.dirs = [\"mine\"] (home/config.json)",
            "skills.dirs = [\"theirs\"] (repo/.servo.json, waits)",
        ]
    );
    let dirs = ["skills".to_owned(), "dirs".to_owned()];
    assert_eq!(
        resolved_value(&place.settings(), &dirs),
        Some(json!(["mine"]))
    );
    place.trust();
    assert_eq!(
        place.lines()[1..],
        ["skills.dirs = [\"theirs\"] (repo/.servo.json)"]
    );
}

#[test]
fn of_the_permissions_the_strictest_stands_whichever_file_is_nearer() {
    let place = Place::new(&json!({"permissions": {
        "mode": "all",
        "read_only_commands": true,
        "approval": {"headless": "never"},
        "commands": {"rm": "deny", "git push": "allow"},
        "files": {"a/**": "deny", "b/**": "ask", "c/**": "ask"},
    }}));
    place.project(
        "repo",
        &json!({"permissions": {
            "mode": "manual",
            "read_only_commands": false,
            "commands": {"rm": "ask", "git push": "ask", "curl": "ask"},
            "files": {"a/**": "ask", "b/**": {"read": "deny", "write": "deny"}},
        }}),
    );
    assert_eq!(
        place.lines(),
        [
            "permissions.approval.headless = \"never\" (home/config.json)",
            "permissions.commands.\"git push\" = \"ask\" (repo/.servo.json)",
            "permissions.commands.curl = \"ask\" (repo/.servo.json)",
            "permissions.commands.rm = \"deny\" (home/config.json)",
            "permissions.files.a/** = \"deny\" (home/config.json)",
            "permissions.files.b/**.read = \"deny\" (repo/.servo.json)",
            "permissions.files.b/**.write = \"deny\" (repo/.servo.json)",
            "permissions.files.c/** = \"ask\" (home/config.json)",
            "permissions.mode = \"manual\" (repo/.servo.json)",
            "permissions.read_only_commands = false (repo/.servo.json)",
        ]
    );
}

#[test]
fn the_command_line_settles_the_mode_over_a_project() {
    let place = Place::new(&json!({"permissions": {"commands": {}}}))
        .over("permissions.mode=all")
        .over("permissions.read_only_commands=true");
    place.project(
        "repo",
        &json!({"permissions": {
            "mode": "manual", "read_only_commands": false, "commands": {"rm": "deny"},
        }}),
    );
    assert_eq!(
        place.lines(),
        [
            "permissions.commands.rm = \"deny\" (repo/.servo.json)",
            "permissions.mode = \"all\" (-c)",
            "permissions.read_only_commands = true (-c)",
        ]
    );
}

#[test]
fn a_named_rule_reads_each_file_as_its_plugin_does() {
    let place = Place::new(&json!({
        "mcp": {"servers": {
            "both": {"command": "mine", "args": ["--mine"]},
            "one": {"command": "one"},
        }},
        "hooks": {"handlers": [1]},
    }));
    place
        .project(
            "repo",
            &json!({
                "mcp": {"servers": {"both": {"command": "theirs"}}},
                "hooks": {"handlers": [2]},
            }),
        )
        .trust();
    assert_eq!(
        place.lines(),
        [
            "hooks.handlers = [1] (home/config.json)",
            "hooks.handlers = [2] (repo/.servo.json)",
            // Not the user's arguments with the project's program.
            "mcp.servers.both.command = \"theirs\" (repo/.servo.json)",
            "mcp.servers.one.command = \"one\" (home/config.json)",
        ]
    );
    let value = |key: &[&str]| resolved_value(&place.settings(), &owned(key));
    assert_eq!(value(&["hooks", "handlers"]), Some(json!([1, 2])));
    assert_eq!(value(&["hooks"]), Some(json!({"handlers": [1, 2]})));
    assert_eq!(
        value(&["mcp", "servers", "both"]),
        Some(json!({"command": "theirs"}))
    );
}

#[test]
fn a_value_is_put_together_from_the_keys_under_it() {
    let place = Place::new(&json!({"bash": {"max_timeout_s": 130}, "tui": {}})).over("theme=dark");
    let settings = place.settings();
    let value = |key: &[&str]| resolved_value(&settings, &owned(key));
    assert_eq!(value(&["bash"]), Some(json!({"max_timeout_s": 130})));
    assert_eq!(value(&["bash", "max_timeout_s"]), Some(json!(130)));
    assert_eq!(value(&["theme"]), Some(json!("dark")));
    assert_eq!(value(&["tui"]), Some(json!({})));
    assert_eq!(value(&["tui", "disabled"]), None);
    assert_eq!(value(&["sandbox"]), None);
    assert_eq!(
        settings[0].source,
        PathBuf::from(place.dir.path())
            .join("home/config.json")
            .display()
            .to_string()
    );
}

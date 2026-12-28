use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use servo_agent_sdk::ListedModel;

use super::*;
use crate::config::{
    Endpoint, KeySource, ModelCatalog, ModelListing, ProjectConfigPolicy, diagnose, load,
    load_prompt_config_report, load_sandbox_config, load_tui_config,
};

fn write_config(dir: &Path, value: &Value) {
    fs::write(dir.join("config.json"), value.to_string()).expect("write the config");
}

fn user_config(model: &str) -> Value {
    json!({
        "model": {"default": format!("openai/{model}")},
        "providers": {"openai": {"base_url": "https://configured.example/v1", "api_key_env": "K"}},
        "bash": {"default_timeout_s": 7},
        "tui": {"bash_verbosity": "output"}
    })
}

fn workspace(config: &Value) -> (tempfile::TempDir, Sources) {
    let dir = tempfile::tempdir().expect("temp dir");
    write_config(dir.path(), config);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("config.json"))
        .with_env("SERVO_HOME", &dir.path().to_string_lossy())
        .with_env("K", "sk-test");
    (dir, sources)
}

fn cache_window(home: &Path, window: u64) {
    let text = json!({"openai": {"models": {"first": {"limit": {"context": window}}}}});
    ModelCatalog::from_catalog(&text.to_string(), 1)
        .expect("a catalog")
        .save(&ModelCatalog::cache_path(home))
        .expect("save the cache");
}

fn window_of(config: &Config) -> Option<u64> {
    config.reasoning_profile(&config.model).context_window
}

#[test]
fn every_view_says_what_its_own_loader_says() {
    let (_dir, sources) = workspace(&user_config("first"));
    let loaded = LoadedConfig::read(&sources).expect("reads");

    let config = loaded.config(None).expect("a model");
    let alone = load(&sources, None).expect("loads");
    assert_eq!(config.model, alone.model);
    assert_eq!(config.endpoint, alone.endpoint);
    assert_eq!(config.bash, alone.bash);
    assert_eq!(
        loaded.prompt_setup(),
        load_prompt_config_report(&sources).expect("loads").0
    );
    assert_eq!(
        loaded.sandbox_setup().sandbox,
        load_sandbox_config(&sources).expect("loads").sandbox
    );
    assert_eq!(loaded.tui(), load_tui_config(&sources).expect("loads"));
}

#[test]
fn a_file_that_does_not_load_fails_the_read() {
    let (_dir, sources) = workspace(&json!({"nonsense": true}));
    assert!(LoadedConfig::read(&sources).is_err());
}

#[test]
fn a_missing_model_fails_only_the_view_that_needs_one() {
    let (_dir, sources) = workspace(&json!({}));
    let loaded = LoadedConfig::read(&sources).expect("reads");

    let error = loaded.config(None).expect_err("no model");
    assert_eq!(error.problem(), "model is not set");
    assert!(loaded.prompt_setup().pricing.is_empty());
}

/// The views are one snapshot; an edit is seen by the next read and never lost
/// to an earlier one.
#[test]
fn an_edit_is_seen_by_the_next_read_and_not_by_views_of_this_one() {
    let (dir, sources) = workspace(&user_config("first"));
    let loaded = LoadedConfig::read(&sources).expect("reads");

    write_config(dir.path(), &user_config("second"));

    assert_eq!(loaded.config(None).expect("a model").model.id, "first");
    let again = LoadedConfig::read(&sources).expect("reads");
    assert_eq!(again.config(None).expect("a model").model.id, "second");
}

#[test]
fn the_catalog_is_read_once_and_a_new_read_sees_a_refreshed_one() {
    let (dir, sources) = workspace(&user_config("first"));
    cache_window(dir.path(), 1000);
    let loaded = LoadedConfig::read(&sources).expect("reads");
    assert_eq!(
        window_of(&loaded.config(None).expect("a model")),
        Some(1000)
    );

    cache_window(dir.path(), 2000);

    assert_eq!(
        window_of(&loaded.config(None).expect("a model")),
        Some(1000)
    );
    let again = LoadedConfig::read(&sources).expect("reads");
    assert_eq!(window_of(&again.config(None).expect("a model")), Some(2000));
}

/// Whether this process has parsed the catalogue under `home`. It is remembered by file,
/// so tests that share a process do not answer for each other.
fn catalog_parsed(home: &Path) -> bool {
    PARSED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&ModelCatalog::cache_path(home))
}

/// The first frame is drawn from these views, and parsing the real catalogue would take
/// a good part of the time it has.
#[test]
fn a_surface_is_set_up_without_parsing_the_catalog() {
    let full: [fn(&LoadedConfig); 2] = [
        |loaded| drop(loaded.prompt_setup()),
        |loaded| drop(loaded.config(None).expect("a model")),
    ];
    for load in full {
        let (dir, sources) = workspace(&user_config("first"));
        cache_window(dir.path(), 1000);
        let sources = sources.with_project_config(ProjectConfigPolicy::UserOnly);
        let loaded = LoadedConfig::read(&sources).expect("reads");

        let surface = (loaded.tui(), loaded.sandbox_setup().plugins);

        assert!(!catalog_parsed(dir.path()));
        load(&loaded);
        assert!(catalog_parsed(dir.path()));
        let setup = loaded.prompt_setup();
        assert_eq!(surface, (setup.tui, setup.plugins));
    }
}

/// The cache file sizing `openai/first` at 1000, parsed by one read, with what it
/// takes to rewrite it: its bytes and modification time.
fn parsed_cache(dir: &Path, sources: &Sources) -> (PathBuf, String, SystemTime) {
    cache_window(dir, 1000);
    assert_eq!(window_read(sources), Some(1000));
    let file = ModelCatalog::cache_path(dir);
    let text = fs::read_to_string(&file).expect("the cache");
    let stamped = fs::metadata(&file)
        .and_then(|metadata| metadata.modified())
        .expect("mtime");
    (file, text, stamped)
}

/// The window a fresh read gives the model.
fn window_read(sources: &Sources) -> Option<u64> {
    let loaded = LoadedConfig::read(sources).expect("reads");
    window_of(&loaded.config(None).expect("a model"))
}

/// Rewrite `file` where it is, so it stays the same file, and stamp it `modified`.
fn rewrite(file: &Path, text: &str, modified: SystemTime) {
    fs::write(file, text).expect("write");
    fs::File::options()
        .write(true)
        .open(file)
        .expect("open")
        .set_modified(modified)
        .expect("set the mtime");
}

#[test]
fn a_later_read_does_not_parse_an_unchanged_catalog_again() {
    let (dir, sources) = workspace(&user_config("first"));
    let (file, text, stamped) = parsed_cache(dir.path(), &sources);

    // The same file, length and modification time: only a parse would tell.
    rewrite(&file, &text.replace("1000", "2000"), stamped);

    assert_eq!(window_read(&sources), Some(1000));
}

#[test]
fn a_later_read_parses_a_changed_catalog() {
    let (dir, sources) = workspace(&user_config("first"));
    let (file, text, stamped) = parsed_cache(dir.path(), &sources);

    let later = stamped + Duration::from_secs(1);
    rewrite(&file, &text.replace("1000", "2000"), later);
    assert_eq!(window_read(&sources), Some(2000));

    rewrite(&file, &text.replace("1000", "300000"), later);
    assert_eq!(window_read(&sources), Some(300_000));

    fs::remove_file(&file).expect("remove");
    assert_eq!(window_read(&sources), None);
}

/// A refresh renames a new file into place, which a coarse filesystem clock can
/// stamp like the one it replaces.
#[cfg(unix)]
#[test]
fn a_later_read_parses_a_catalog_renamed_into_place() {
    let (dir, sources) = workspace(&user_config("first"));
    let (file, text, stamped) = parsed_cache(dir.path(), &sources);

    let next = file.with_extension("next");
    rewrite(&next, &text.replace("1000", "2000"), stamped);
    fs::rename(&next, &file).expect("rename");

    assert_eq!(window_read(&sources), Some(2000));
}

/// A read that failed, for want of a descriptor say, must not stand for the file.
#[test]
fn a_catalog_that_did_not_parse_is_not_remembered() {
    let (dir, sources) = workspace(&user_config("first"));
    let (file, text, stamped) = parsed_cache(dir.path(), &sources);
    let later = stamped + Duration::from_secs(1);
    rewrite(&file, &"x".repeat(text.len()), later);
    assert_eq!(window_read(&sources), None);

    rewrite(&file, &text, later);

    assert_eq!(window_read(&sources), Some(1000));
}

#[test]
fn a_second_selection_can_drop_the_default_endpoint_overrides() {
    let (_dir, sources) = workspace(&user_config("first"));
    let sources = sources.with_env("SERVO_BASE_URL", "https://override.example/v1");
    let loaded = LoadedConfig::read(&sources).expect("reads");
    assert_eq!(
        loaded.config(None).expect("a model").endpoint.base_url,
        "https://override.example/v1"
    );

    let without = loaded.without_default_overrides();

    assert_eq!(
        without.config(None).expect("a model").endpoint.base_url,
        "https://configured.example/v1"
    );
    assert!(!without.sources().env.contains_key("SERVO_BASE_URL"));
}

#[test]
fn its_debug_form_prints_no_environment_value() {
    let (dir, sources) = workspace(&user_config("first"));
    let shown = format!("{:?}", LoadedConfig::read(&sources).expect("reads"));

    assert!(shown.contains(&*dir.path().to_string_lossy()), "{shown}");
    assert!(!shown.contains("sk-test"), "{shown}");
}

/// What a provider lists as a decision model answers questions and holds no conversation,
/// also where no preset knows its name.
#[test]
fn a_listed_decision_model_reviews_and_holds_no_conversation() {
    let zen = "https://opencode.ai/inference/openai/v1";
    let config = |model: Value, own: Value| {
        json!({"model": model, "providers": {"zen": {
            "base_url": zen, "api": "chat_completions", "api_key_env": "K", "models": own,
        }}})
    };
    let read = |config: &Value| {
        let (dir, mut sources) = workspace(config);
        let endpoint = Endpoint {
            api: "chat_completions".to_owned(),
            base_url: zen.to_owned(),
            key: KeySource::Env("K".to_owned()),
            extra_body: serde_json::Map::new(),
            headers: BTreeMap::new(),
        };
        let judge = ListedModel::new("judge-1").with_decides(true);
        let listing = ModelListing::new(
            Some(vec![ListedModel::new("chat"), judge]),
            SystemTime::now(),
        );
        crate::provider::keep_listing(&sources.env, &endpoint, &listing).expect("kept");
        let loaded = load(&sources, None);
        (dir, loaded, diagnose(&mut sources))
    };

    for (model, own, key) in [
        (
            json!({"default": "zen/judge-1"}),
            json!({}),
            "model.default",
        ),
        (
            json!({"default": "zen/chat", "summarizer": "zen/judge-1"}),
            json!({}),
            "model.summarizer",
        ),
        (
            json!({"default": "zen/chat", "backup": ["zen/judge-1"]}),
            json!({}),
            "model.backup",
        ),
        (
            json!({"default": "zen/chat"}),
            json!({"chat": {"backup": ["zen/judge-1"]}}),
            "providers.zen.models.chat.backup",
        ),
    ] {
        let (_dir, loaded, diagnosis) = read(&config(model, own));
        let refused = loaded.expect_err("refused").to_string();
        assert!(refused.contains(key), "{refused}");
        assert!(refused.contains("a decision model"), "{refused}");
        assert_eq!(diagnosis.errors.len(), 1, "{key}: {:?}", diagnosis.errors);
    }

    let reviewed = json!({"default": "zen/chat", "permissions": "zen/judge-1"});
    let (_dir, loaded, _) = read(&config(reviewed, json!({})));
    let loaded = loaded.expect("a decision model can review");
    let reviewer = loaded.reviewer.clone().expect("a reviewer");
    let env = BTreeMap::from([("K".to_owned(), "sk-test".to_owned())]);
    let asked = loaded.resolve_reviewer(&reviewer, &env).expect("resolves");
    assert_eq!(
        (&*asked.api, &*asked.base_url),
        ("systemone", "https://opencode.ai/inference/systemone/v1")
    );
}

/// A person who says how a model is asked knows better than the list.
#[test]
fn an_api_given_for_a_model_wins_over_its_mark() {
    let judge = ListedModel::new("judge-1").with_decides(true);
    let listing = ModelListing::new(Some(vec![judge]), SystemTime::now());
    let mut entry = ProviderConfig::default().with_listed_decisions(Some(&listing));
    assert_eq!(entry.api_for("judge-1"), "systemone");
    assert_eq!(entry.api_for("other"), "chat_completions");
    entry
        .api_by_model
        .insert("judge-*".to_owned(), "chat_completions".to_owned());
    assert_eq!(entry.api_for("judge-1"), "chat_completions");
}

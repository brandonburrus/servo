use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;
use crate::providers::admin::Admin;
use servo_agent_sdk::{ListedModel, ProviderAdmin as _};

/// The reviewers a person with `config` and `env` is offered, whose commands `used` get.
async fn offered(
    config: &Value,
    env: &[&str],
    used: &[&str],
    also: Option<&str>,
) -> Vec<ReviewerChoice> {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path: PathBuf = dir.path().join("config.json");
    std::fs::write(&path, config.to_string()).expect("writes");
    let mut sources = Sources::new(dir.path()).with_user_config(path);
    sources = sources.with_env("SERVO_HOME", &dir.path().display().to_string());
    for item in env {
        let (name, value) = item.split_once('=').unwrap_or((item, "a-key"));
        sources = sources.with_env(name, value);
    }
    list(&sources);
    let used: Vec<String> = used.iter().map(|&model| model.to_owned()).collect();
    let admin = Admin::reading(sources);
    let offered = admin.reviewers(&used, also).await.expect("it reads");
    offered.choices
}

/// OpenCode was asked for its models before.
fn list(sources: &Sources) {
    let endpoint = servo_agent_core::Endpoint {
        api: "chat_completions".to_owned(),
        base_url: "https://opencode.ai/inference/openai/v1".to_owned(),
        key: servo_agent_core::KeySource::Env("OPENCODE_API_KEY".to_owned()),
        extra_body: serde_json::Map::new(),
        headers: BTreeMap::new(),
    };
    let decision = |id: &str| ListedModel::new(id).with_decides(true);
    let models = vec![
        ListedModel::new("chat"),
        decision("jev-1.14"),
        decision("jev-1.16"),
        decision("gemini-decision-1"),
    ];
    let listing = servo_agent_core::ModelListing::new(Some(models), std::time::SystemTime::now());
    servo_agent_core::keep_listing(&sources.env, &endpoint, &listing).expect("kept");
}

fn anthropic() -> Value {
    json!({
        "model": {"default": "anthropic/large"},
        "providers": {"anthropic": {
            "preset": "anthropic", "api_key_env": KEY, "models": {"large": {}, "small": {}},
        }},
    })
}

fn models(choices: &[ReviewerChoice]) -> Vec<&str> {
    choices.iter().map(|choice| &*choice.model).collect()
}

const KEY: &str = "ANTHROPIC_API_KEY";

#[tokio::test]
async fn jev_is_offered_before_it_is_set_up_and_says_who_is_new() {
    let choices = offered(&anthropic(), &[KEY], &["anthropic/large"], None).await;
    assert_eq!(
        models(&choices),
        ["typesafe/jev-1.16.0", "anthropic/small", "anthropic/large"]
    );
    let jev = &choices[0];
    assert_eq!((&*jev.title, &*jev.provider), ("Jev 1.16", "TypeSafe"));
    assert!(jev.decides && !jev.fallback);
    assert_eq!(jev.receives, ["TypeSafe"]);
    assert_eq!(jev.new_to, ["TypeSafe"]);
    assert_eq!(jev.price.map(|price| price.input_micros), Some(42_000));
    assert!(jev.flag_above.is_some());
    let setup = jev.setup.as_ref().expect("it has no key yet");
    assert_eq!(setup.name, "typesafe");
    assert_eq!(setup.key_env, ["TYPESAFE_API_KEY"]);
    assert!(setup.key_env_set.is_empty());

    let small = &choices[1];
    assert_eq!(small.receives, ["Anthropic"]);
    assert!(small.new_to.is_empty(), "it is sent the conversation");
    assert!(small.setup.is_none() && small.flag_above.is_none());
    let anyway = &choices[2];
    assert!(anyway.fallback);
    assert_eq!(anyway.title, "The model you start with");
}

#[tokio::test]
async fn a_gateway_that_is_set_up_offers_jev_and_names_who_it_passes_commands_to() {
    let mut config = anthropic();
    config["providers"]["openrouter"] =
        json!({"preset": "openrouter", "api_key_env": "OPENROUTER_API_KEY"});
    config["model"]["permissions"] = "openrouter/typesafe/jev-1.16".into();
    let env = [KEY, "OPENROUTER_API_KEY", "TYPESAFE_API_KEY"];
    let choices = offered(&config, &env, &["anthropic/large"], None).await;
    let through = choices
        .iter()
        .find(|choice| choice.model == "openrouter/typesafe/jev-1.16")
        .expect("it is offered");
    assert_eq!(through.receives, ["OpenRouter", "TypeSafe"]);
    assert_eq!(through.new_to, ["OpenRouter", "TypeSafe"]);
    assert!(through.setup.is_none());
    let own = choices[0]
        .setup
        .as_ref()
        .expect("the provider is not added");
    assert_eq!(own.key_env_set, ["TYPESAFE_API_KEY"]);

    // Once it reviews, neither is new.
    let used = ["anthropic/large", "openrouter/typesafe/jev-1.16"];
    let choices = offered(&config, &env, &used, None).await;
    assert!(choices.iter().all(|choice| choice.new_to.is_empty()));
}

#[tokio::test]
async fn a_model_without_a_key_is_offered_only_when_it_is_asked_for() {
    let mut config = anthropic();
    config["providers"]["xai"] =
        json!({"preset": "xai", "api_key_env": "XAI_API_KEY", "models": {"grok": {}}});
    let used = ["anthropic/large"];
    let choices = offered(&config, &[KEY], &used, None).await;
    assert!(!models(&choices).contains(&"xai/grok"));
    let choices = offered(&config, &[KEY], &used, Some("xai/grok")).await;
    let grok = choices.iter().find(|choice| choice.model == "xai/grok");
    assert_eq!(grok.expect("it was named").new_to, ["xAI"]);
}

#[tokio::test]
async fn once_typesafe_is_set_up_its_own_entry_is_offered() {
    let mut config = anthropic();
    config["providers"]["jev"] = json!({"preset": "typesafe", "api_key_env": "TYPESAFE_API_KEY"});
    let env = [KEY, "TYPESAFE_API_KEY"];
    let choices = offered(&config, &env, &["anthropic/large"], None).await;
    assert_eq!(choices[0].model, "jev/jev-1.16.0");
    assert!(choices[0].setup.is_none(), "nothing is left to add");
    let decides = choices.iter().filter(|choice| choice.decides);
    assert_eq!(decides.count(), 1);
}

/// They are offered nowhere else, since none can hold a conversation.
#[tokio::test]
async fn what_a_provider_lists_for_decisions_is_offered_beside_the_newest_jev() {
    let mut config = anthropic();
    config["providers"]["zen"] = json!({"preset": "opencode", "api_key_env": "OPENCODE_API_KEY"});
    let env = [KEY, "OPENCODE_API_KEY"];
    let choices = offered(&config, &env, &["anthropic/large"], None).await;
    let decides: Vec<&str> = choices
        .iter()
        .filter(|choice| choice.decides)
        .map(|choice| &*choice.model)
        .collect();
    assert_eq!(
        decides,
        [
            "typesafe/jev-1.16.0",
            "zen/jev-1.16",
            "zen/gemini-decision-1"
        ]
    );
    let gemini = choices
        .iter()
        .find(|choice| choice.model == "zen/gemini-decision-1")
        .expect("it is offered");
    assert_eq!(gemini.receives, ["OpenCode", SOMEONE]);
    assert_eq!(gemini.flag_above.as_deref(), Some("0.2"));
}

#[tokio::test]
async fn a_provider_that_the_environment_defines_reviews_too() {
    let env = ["SERVO_MODEL=mine/m", "SERVO_BASE_URL=https://llm.test/v1"];
    let choices = offered(&json!({}), &env, &["mine/m"], None).await;
    let anyway = choices.last().expect("the one that reviews");
    assert!(anyway.fallback);
    assert_eq!((&*anyway.model, &*anyway.provider), ("mine/m", "mine"));
    assert_eq!(anyway.receives, ["llm.test"]);
    assert!(anyway.new_to.is_empty());

    // It also moves a provider that the config has.
    let env = [KEY, "SERVO_BASE_URL=https://llm.test/v1"];
    let choices = offered(&anthropic(), &env, &["anthropic/large"], None).await;
    let anyway = choices.last().expect("the one that reviews");
    assert_eq!(anyway.receives, ["llm.test"]);
}

#[test]
fn a_host_is_read_without_its_login_or_port() {
    for (url, is) in [
        ("https://me:pass@llm.test:8443/v1?x=@y", "llm.test"),
        ("http://[::1]:80/v1", "::1"),
        ("http://127.0.0.1:11434", "127.0.0.1"),
    ] {
        assert_eq!(host(url), is);
    }
    assert!(is_here("::1") && is_here("127.0.0.1") && is_here("localhost"));
    assert!(!is_here("llm.test"));
}

#[test]
fn a_version_of_jev_is_called_by_its_short_number() {
    for (model, called) in [
        ("jev-1.16.0", "Jev 1.16"),
        ("typesafe/jev-1.16", "Jev 1.16"),
        ("jev-1.16.2", "Jev 1.16.2"),
        ("jev-latest", "Jev latest"),
        ("other", "other"),
    ] {
        assert_eq!(title(model), called);
    }
}

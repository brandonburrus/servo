use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{OffersState, SecretValue};

use super::*;

/// A home with a config in it, and what sets providers up there.
struct Home {
    dir: tempfile::TempDir,
    admin: Admin,
    added: Arc<AtomicUsize>,
}

impl Home {
    fn new(config: &Value, env: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("config.json");
        std::fs::write(&path, config.to_string()).expect("writes");
        let mut sources = Sources::new(dir.path()).with_user_config(path);
        let home = dir.path().display().to_string();
        for (name, value) in [("SERVO_HOME", home.as_str())].iter().chain(env) {
            sources = sources.with_env(name, value);
        }
        let added = Arc::new(AtomicUsize::new(0));
        let told = Arc::clone(&added);
        let admin = Admin {
            sources: Arc::new(move || Ok(sources.clone())),
            given: Given::default(),
            has_model: Arc::new(|| false),
            added: Arc::new(move || {
                told.fetch_add(1, Ordering::SeqCst);
            }),
        };
        Self { dir, admin, added }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("config.json")
    }

    fn config(&self) -> Value {
        let text = std::fs::read_to_string(self.path()).expect("a config");
        serde_json::from_str(&text).expect("JSON")
    }
}

/// A provider that lists two models to who has the key `good`.
pub(crate) fn provider() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("an address");
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let mut connection = connection.expect("somebody asks");
            let mut asked = Vec::new();
            while !asked.ends_with(b"\r\n\r\n") {
                let mut chunk = [0_u8; 4_096];
                match connection.read(&mut chunk) {
                    Ok(read) if read > 0 => asked.extend_from_slice(&chunk[..read]),
                    _ => break,
                }
            }
            let asked = String::from_utf8_lossy(&asked).to_lowercase();
            let (status, body) = match asked.contains("authorization: bearer good\r\n") {
                true => ("200 OK", r#"{"data": [{"id": "large"}, {"id": "small"}]}"#),
                false => ("401 Unauthorized", "no such key"),
            };
            let length = body.len();
            let _ = write!(
                connection,
                "HTTP/1.1 {status}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
            );
        }
    });
    format!("http://{address}/v1")
}

fn setup(url: &str, variable: &str) -> ProviderSetup {
    ProviderSetup::new("work")
        .with_api(Some("chat_completions".to_owned()))
        .with_base_url(Some(url.to_owned()))
        .with_key(SetupKey::Env(variable.to_owned()))
}

#[tokio::test]
async fn a_provider_is_checked_without_a_trace_and_then_added() {
    let url = provider();
    let home = Home::new(&json!({}), &[("GOOD", "good"), ("BAD", "bad")]);
    assert!(home.admin.needs_setup().await.expect("it reads"));

    let refused = home.admin.check(&setup(&url, "BAD")).await;
    let refused = refused.expect_err("a bad key").to_string();
    assert!(refused.contains("check the key in $BAD"), "{refused}");

    let checked = home.admin.check(&setup(&url, "GOOD")).await.expect("good");
    let ids: Vec<&str> = checked.models.iter().map(|model| &*model.id).collect();
    assert_eq!(ids, ["large", "small"]);
    assert_eq!(checked.note, None);
    assert_eq!(home.config(), json!({}), "a check writes nothing");

    let chosen = setup(&url, "GOOD")
        .with_default_model(Some("small".to_owned()))
        .with_default_effort(Some("high".to_owned()));
    let added = home.admin.add(&chosen).await.expect("it is written");
    assert_eq!(added.name, "work");
    assert_eq!(added.path, home.path().display().to_string());
    assert_eq!(home.added.load(Ordering::SeqCst), 1);
    assert_eq!(home.config()["model"]["default"], "work/small");
    assert_eq!(home.config()["providers"]["work"]["api_key_env"], "GOOD");
    assert!(!home.admin.needs_setup().await.expect("it reads"));

    let listed = home.admin.providers().await.expect("it reads");
    assert_eq!(
        listed,
        [
            ConfiguredProvider::new("work", "chat_completions", "$GOOD (set)")
                .with_base_url(url.clone())
                .with_default_model(Some("small".to_owned()))
        ]
    );

    let said = home.admin.test("work").await.expect("it answers");
    assert!(said.contains("work lists 2 models"), "{said}");
    assert!(said.contains("work/small"), "{said}");
    let unknown = home.admin.test("nobody").await.expect_err("not there");
    assert!(unknown.to_string().contains("are work"), "{unknown}");

    let kept = home.admin.remove("work").await.expect_err("in use");
    assert!(kept.to_string().contains("model.default"), "{kept}");
}

/// The first setup shows prices, so it brings the catalog when there is none.
#[tokio::test]
async fn a_first_check_knows_what_the_models_cost() {
    let catalog = json!({"work": {"models": {"large": {
        "limit": {"context": 1_000},
        "cost": {"input": 1, "output": 2},
    }}}});
    let (listener, body) = (
        TcpListener::bind("127.0.0.1:0").expect("a port"),
        catalog.to_string(),
    );
    let catalog = format!("http://{}/", listener.local_addr().expect("an address"));
    std::thread::spawn(move || {
        let (mut connection, _) = listener.accept().expect("somebody asks");
        let _ = connection.read(&mut [0_u8; 4_096]);
        let length = body.len();
        let _ = write!(
            connection,
            "HTTP/1.1 200 OK\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
        );
    });
    let env = [("GOOD", "good"), ("SERVO_MODELS_DEV_URL", catalog.as_str())];
    let home = Home::new(&json!({}), &env);
    let checked = home.admin.check(&setup(&provider(), "GOOD")).await;
    let models = checked.expect("good").models;
    assert_eq!(models[0].id, "large");
    assert_eq!(models[0].context_window, Some(1_000));
    assert!(models[0].price.is_some());
}

#[tokio::test]
async fn a_provider_is_tested_before_a_model_is_chosen() {
    let entry = json!({"api": "chat_completions", "base_url": provider(), "api_key_env": "GOOD"});
    let home = Home::new(&json!({"providers": {"work": entry}}), &[("GOOD", "good")]);
    let said = home.admin.test("work").await.expect("it answers");
    assert!(said.starts_with("work lists 2 models at "), "{said}");
    assert!(!said.contains("no-model-chosen"), "{said}");
    let unknown = home.admin.test("other").await.expect_err("not there");
    assert!(
        unknown.to_string().contains("other is not configured"),
        "{unknown}"
    );
}

#[tokio::test]
async fn the_models_are_listed_before_and_after_one_is_the_default() {
    let nothing = Home::new(&json!({}), &[]);
    let offers = nothing.admin.models(false).await.expect("it reads");
    assert_eq!(offers, ModelOffers::default());

    let entry = json!({"api": "chat_completions", "base_url": provider(), "api_key_env": "GOOD"});
    let lost = json!({"preset": "openai", "api_key_env": "LOST"});
    let config = json!({"providers": {"work": entry, "lost": lost}});
    let home = Home::new(&config, &[("GOOD", "good")]);
    let offers = home.admin.models(true).await.expect("it answers");
    assert_eq!((offers.current.as_str(), &offers.default), ("", &None));
    let of = |offers: &ModelOffers, name: &str| {
        let found = offers.providers.iter().find(|it| it.name == name);
        found.expect("it is configured").clone()
    };
    let ids: Vec<String> = of(&offers, "work")
        .models
        .into_iter()
        .map(|it| it.id)
        .collect();
    assert_eq!(
        ids,
        ["large", "small"],
        "and none that stands in for a default"
    );
    let state = of(&offers, "lost").state;
    assert_eq!(
        state,
        OffersState::KeyMissing {
            key: "$LOST".to_owned()
        }
    );
    let listed = home.admin.providers().await.expect("it reads");
    let lost = listed.iter().find(|it| it.name == "lost").expect("listed");
    assert!(lost.key_missing);
    assert_eq!(lost.title.as_deref(), Some("OpenAI"));

    let path = home
        .admin
        .set_default("work/large".to_owned(), Some("high".to_owned()));
    assert_eq!(
        path.await.expect("saved"),
        home.path().display().to_string()
    );
    assert_eq!(home.config()["model"]["default"], "work/large");
    let effort = "/providers/work/models/large/default_reasoning_effort";
    assert_eq!(home.config().pointer(effort), Some(&json!("high")));
    let offers = home.admin.models(false).await.expect("it reads");
    assert_eq!(offers.current, "work/large");
    assert_eq!(offers.default.as_deref(), Some("work/large"));

    let again = home.admin.set_default("work/large".to_owned(), None).await;
    again.expect("saved");
    assert_eq!(home.config().pointer(effort), None, "left to the model");
    let refused = home.admin.set_default("large".to_owned(), None).await;
    let refused = refused.expect_err("whose is it").to_string();
    assert!(refused.contains("which provider's"), "{refused}");
    let refused = home
        .admin
        .set_default("nobody/large".to_owned(), None)
        .await;
    refused.expect_err("nobody has it");
    assert_eq!(home.config()["model"]["default"], "work/large");
}

#[tokio::test]
async fn one_that_nothing_uses_is_removed() {
    let config = json!({"providers": {"a": {"base_url": "http://a.test", "api_key_env": "K"}}});
    let home = Home::new(&config, &[]);
    let removed = home.admin.remove("a").await.expect("it goes");
    assert_eq!(removed.secret, None);
    assert_eq!(home.config().pointer("/providers/a"), None);
}

/// A name that the person gave and that does not resolve is an error to be told of, not
/// a reason to start over.
#[tokio::test]
async fn a_model_that_was_named_needs_no_setup() {
    let named = Home::new(&json!({}), &[("SERVO_MODEL", "a/b")]);
    assert!(!named.admin.needs_setup().await.expect("it reads"));
}

#[tokio::test]
async fn the_choices_are_the_built_in_ones_and_then_the_catalogs() {
    let config = json!({"providers": {"openai": {"preset": "openai"}}});
    let home = Home::new(&config, &[("GEMINI_API_KEY", "k"), ("NEW_KEY", "k")]);
    let catalog = r#"{
        "openai": {"npm": "x", "models": {}},
        "newco": {"name": "New Co", "npm": "x", "env": ["NEW_KEY"],
            "api": "https://${REGION}.new.test/v1", "models": {}},
        "asks": {"npm": "x", "models": {}},
        "open-air": {"npm": "x", "api": "http://plain.test/v1", "models": {}},
        "here": {"npm": "x", "api": "http://127.0.0.1:1234/v1x", "models": {}},
        "near": {"npm": "x", "api": "http://localhost.evil.test/v1", "models": {}}
    }"#;
    ModelCatalog::from_catalog(catalog, 1)
        .expect("a catalog")
        .save(&ModelCatalog::cache_path(home.dir.path()))
        .expect("it is kept");

    let choices = home.admin.choices().await.expect("it reads").providers;
    let named = |name: &str| choices.iter().find(|choice| choice.name == name);
    assert_eq!(choices[0].title, "Anthropic");
    assert!(named("openai").is_none(), "the name is taken");
    let second = named("openai-2").expect("under a name that is free");
    assert_eq!(second.preset.as_deref(), Some("openai"));
    assert_eq!(
        named("google").expect("built in").key_env_set,
        ["GEMINI_API_KEY"]
    );
    assert!(named("ollama").expect("built in").local);
    assert!(
        named("typesafe").is_none(),
        "its models hold no conversation"
    );

    let untested: Vec<&str> = choices
        .iter()
        .filter(|choice| choice.untested)
        .map(|choice| &*choice.name)
        .collect();
    assert_eq!(
        untested,
        ["asks", "here", "newco"],
        "no key goes out in the clear"
    );
    let new = named("newco").expect("from the catalog");
    assert_eq!(new.title, "New Co");
    assert_eq!(new.key_env_set, ["NEW_KEY"]);
    assert_eq!(new.base_url, "https://${REGION}.new.test/v1");
}

#[test]
fn a_setup_names_a_built_in_provider_or_is_refused() {
    let key = SetupKey::Given(SecretValue::new("sk"));
    let known = ProviderSetup::new("a")
        .with_preset(Some("anthropic".to_owned()))
        .with_key(key);
    let known = adding(&known).expect("there is one");
    assert_eq!(known.key.expect("a key").expose_secret(), "sk");
    assert!(!known.provider.default);
    let unknown = ProviderSetup::new("a").with_preset(Some("nobody".to_owned()));
    let refused = adding(&unknown).expect_err("there is none");
    assert!(refused.message().contains("nobody"));
}

#[test]
fn what_a_check_leaves_open_is_said() {
    let checked = |key| ProviderCheck {
        listing: servo_agent_core::ModelListing::new(None, std::time::SystemTime::now()),
        key,
    };
    assert_eq!(note(&checked(KeyVerdict::Accepted)), None);
    let credit = note(&checked(KeyVerdict::NoCredit)).expect("said");
    assert!(credit.contains("no credit"), "{credit}");
    let open = note(&checked(KeyVerdict::NotChecked)).expect("said");
    assert!(open.contains("was not checked"), "{open}");
}

#[test]
fn only_https_or_an_address_of_this_machine_is_private() {
    for url in [
        "https://api.example.test/v1",
        "http://127.0.0.1:11434/v1",
        "http://[::1]:8080",
        "${BASE}/v1",
    ] {
        assert!(super::is_private(url), "{url}");
    }
    for url in [
        "http://127.0.0.1:80@example.test/v1",
        "http://localhost:80@example.test/v1",
        "http://api.example.test/v1",
    ] {
        assert!(!super::is_private(url), "{url}");
    }
}

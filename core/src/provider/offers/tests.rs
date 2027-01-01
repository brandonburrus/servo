use std::collections::BTreeMap;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{DecisionFactory, ProviderFactory, ReasoningEffort};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;
use crate::config::{ModelCatalog, Sources, load};
use crate::provider::{ChatCompletionsFactory, SystemOneFactory};
use crate::session::Providers as _;

/// A server that answers each request with the next of `replies`, after `wait`.
async fn serve(replies: Vec<(u16, Value)>, wait: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    tokio::spawn(async move {
        for (status, body) in replies {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut chunk = [0_u8; 4_096];
                let read = socket.read(&mut chunk).await.expect("reads");
                assert_ne!(read, 0, "the request broke off");
                request.extend_from_slice(&chunk[..read]);
            }
            tokio::time::sleep(wait).await;
            let body = body.to_string();
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all((head + &body).as_bytes()).await;
        }
    });
    format!("http://{address}/v1")
}

/// What `config` configures, with its caches under a home of its own.
fn configured(config: &Value, catalog: &Value) -> (tempfile::TempDir, ConfiguredProviders) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(&path, config.to_string()).expect("writes");
    let home = dir.path().join("servo");
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("K", "sk-test")
        .with_env("SERVO_HOME", home.to_str().expect("utf-8"));
    let mut config = load(&sources, None).expect("loads");
    config.catalog = ModelCatalog::from_catalog(&catalog.to_string(), 1).expect("a catalog");
    let providers = ConfiguredProviders::new(config, sources.env, None)
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    (dir, providers)
}

fn asked(current: &str, conversation_tokens: u64) -> OffersAsked {
    OffersAsked {
        current: current.to_owned(),
        conversation_tokens,
        ..OffersAsked::default()
    }
}

fn dated(released: &str) -> Value {
    json!({"release_date": released, "tool_call": true, "limit": {"context": 200_000, "output": 8_000}})
}

fn one_provider(url: &str) -> Value {
    json!({
        "model": {"default": "acme/old"},
        "providers": {"acme": {"base_url": url, "api_key_env": "K"}}
    })
}

#[tokio::test]
async fn the_newest_models_come_first_and_what_was_named_is_always_there() {
    let ids = ["old", "a", "b", "b-20260801", "c", "d", "e", "mute"];
    let list: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
    let url = serve(vec![(200, json!({"data": list}))], Duration::ZERO).await;
    let mut mute = dated("2026-12-01");
    mute["tool_call"] = json!(false);
    let catalog = json!({"acme": {"models": {
        "old": dated("2024-01-01"),
        "a": dated("2026-05-01"),
        "b": dated("2026-08-01"),
        "b-20260801": dated("2026-08-01"),
        "c": dated("2026-07-01"),
        "d": dated("2026-06-01"),
        "e": dated("2025-01-01"),
        "mute": mute,
    }}});
    let mut config = one_provider(&url);
    config["providers"]["acme"]["models"] = json!({"mine": {}});
    let (_dir, providers) = configured(&config, &catalog);

    let offers = providers
        .offer(asked("acme/old", 10))
        .await
        .expect("offers");

    assert_eq!(offers.current, "acme/old");
    assert_eq!(offers.default.as_deref(), Some("acme/old"));
    let [acme] = offers.providers.as_slice() else {
        panic!("one provider: {offers:?}");
    };
    assert_eq!(acme.state, OffersState::Listed);
    assert!(acme.listed_at.is_some());
    let order: Vec<&str> = acme.models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(
        order,
        ["mute", "b", "b-20260801", "c", "d", "a", "e", "old", "mine"]
    );
    let featured: Vec<&str> = acme
        .models
        .iter()
        .filter(|model| model.featured)
        .map(|model| model.id.as_str())
        .collect();
    assert_eq!(featured, ["b", "c", "d", "a", "old", "mine"]);
    assert_eq!(acme.models[0].unusable, Some(Unusable::NoTools));

    // The server answers once: the list that was kept is what is offered now.
    let again = providers
        .offer(asked("acme/old", 10))
        .await
        .expect("offers");
    assert_eq!(again.providers, offers.providers);
}

/// One that answers questions holds no conversation, wherever it is served.
#[tokio::test]
async fn a_decision_model_is_not_offered() {
    let list = json!({"data": [{"id": "old"}, {"id": "typesafe/jev-1.13"}]});
    let url = serve(vec![(200, list)], Duration::ZERO).await;
    let mut config = one_provider(&url);
    config["providers"]["acme"]["api_by_model"] = json!({"typesafe/jev*": "systemone"});
    config["providers"]["typesafe"] =
        json!({"api": "systemone", "base_url": "http://127.0.0.1:1/v1", "api_key_env": "K"});
    config["model"]["permissions"] = json!("acme/typesafe/jev-1.13");
    let (_dir, providers) = configured(&config, &json!({}));
    let providers =
        providers.with_decision_factories([Arc::new(SystemOneFactory) as Arc<dyn DecisionFactory>]);

    let offers = providers
        .offer(asked("acme/old", 10))
        .await
        .expect("offers");

    let [acme] = offers.providers.as_slice() else {
        panic!("one provider: {offers:?}");
    };
    let ids: Vec<&str> = acme.models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["old"]);
    let reviewer = providers.config().reviewer.clone().expect("a reviewer");
    assert!(providers.decides(&reviewer.model));
    let endpoint = providers
        .config()
        .resolve_reviewer(&reviewer, &providers.env);
    assert_eq!(endpoint.expect("an endpoint").api, "systemone");
}

/// The provider's own mark is enough, without a word about it in the config, and also when it
/// was read after the config was.
#[tokio::test]
async fn a_model_listed_for_decisions_is_neither_offered_nor_taken() {
    let list = json!({"data": [{"id": "old"}, {"id": "judge-1", "type": "decision"}]});
    let url = serve(vec![(200, list)], Duration::ZERO).await;
    let (_dir, providers) = configured(&one_provider(&url), &json!({}));

    let offers = providers
        .offer(asked("acme/old", 10))
        .await
        .expect("offers");

    let models = &offers.providers[0].models;
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["old"]);
    let refused = providers.resolve("acme/judge-1").err().expect("refused");
    assert!(
        refused
            .to_string()
            .contains("acme/judge-1 is a decision model"),
        "{refused}"
    );
    let judge = ResolvedModel {
        provider: "acme".to_owned(),
        id: "judge-1".to_owned(),
    };
    let endpoint = providers.config().model_endpoint(&judge, &providers.env);
    let refused = providers.lazy_provider(judge, endpoint.expect("an endpoint"));
    assert!(refused.is_err(), "nor as a backup or for summaries");
}

#[tokio::test]
async fn a_model_says_what_it_costs_reads_and_takes() {
    let url = serve(
        vec![(200, json!({"data": [{"id": "old"}, {"id": "bare"}]}))],
        Duration::ZERO,
    )
    .await;
    let catalog = json!({"acme": {"models": {"old": {
        "tool_call": true,
        "limit": {"context": 100_000, "output": 8_000},
        "cost": {"input": 2.0, "output": 10.0, "cache_read": 0.2, "cache_write": 2.5},
        "modalities": {"input": ["text", "image"]},
        "reasoning": true,
        "reasoning_options": [{"type": "effort", "values": ["low", "high"]}],
    }}}});
    let (_dir, providers) = configured(&one_provider(&url), &catalog);
    let mut request = asked("acme/old", 142_000);
    request.efforts.insert(
        "acme/old".to_owned(),
        ReasoningEffort::parse("high").expect("a level"),
    );

    let offers = providers.offer(request).await.expect("offers");
    let old = &offers.providers[0].models[0];
    assert_eq!(old.context_window, Some(100_000));
    assert_eq!(old.unusable, Some(Unusable::WindowTooSmall));
    // 142,000 tokens written to the cache at $2.50 a million.
    assert_eq!(
        old.price,
        Some(OfferedPrice::new(2_000_000, 10_000_000, 355_000))
    );
    assert_eq!(old.inputs, Some(vec!["image".to_owned()]));
    assert_eq!(old.efforts, Some(vec!["low".to_owned(), "high".to_owned()]));
    assert_eq!(old.effort.as_deref(), Some("high"));
    // What nobody states stays unknown.
    assert_eq!(
        offers.providers[0].models[1],
        OfferedModel::new("bare").with_featured(true)
    );
}

#[tokio::test]
async fn a_local_model_is_free_and_a_stated_price_wins() {
    let url = serve(vec![(200, json!({"data": [{"id": "m"}]}))], Duration::ZERO).await;
    let config = json!({"model": {"default": "acme/m"}, "providers": {"acme": {
        "preset": "ollama",
        "base_url": url,
        "models": {"paid": {"pricing": {"input_per_mtok": 1, "output_per_mtok": 2}}},
    }}});
    let (_dir, providers) = configured(&config, &json!({}));

    let offers = providers
        .offer(asked("acme/m", 1_000))
        .await
        .expect("offers");
    let price = |id: &str| {
        let mut models = offers.providers[0].models.iter();
        models.find(|model| model.id == id).expect("offered").price
    };
    assert_eq!(price("m"), Some(OfferedPrice::default()));
    assert_eq!(
        price("paid"),
        Some(OfferedPrice::new(1_000_000, 2_000_000, 1_000))
    );
}

#[tokio::test]
async fn a_provider_that_cannot_be_used_says_why_and_leaves_the_others() {
    let refusing = serve(
        vec![(401, json!({"error": {"message": "no"}}))],
        Duration::ZERO,
    )
    .await;
    let unlisted = serve(vec![(404, json!({}))], Duration::ZERO).await;
    let config = json!({
        "model": {"default": "unlisted/mine"},
        "providers": {
            "refusing": {"base_url": refusing, "api_key_env": "K"},
            "keyless": {"base_url": "https://keyless.example/v1", "api_key_env": "NOT_SET"},
            "lmstudio": {"preset": "lmstudio", "base_url": "http://127.0.0.1:1/v1"},
            "gone": {"base_url": "http://127.0.0.1:1/v1", "api_key_env": "K"},
            "unlisted": {"base_url": unlisted, "api_key_env": "K"},
        }
    });
    let (_dir, providers) = configured(&config, &json!({}));

    let offers = providers
        .offer(asked("unlisted/mine", 0))
        .await
        .expect("offers");
    let states: BTreeMap<&str, &OffersState> = offers
        .providers
        .iter()
        .map(|provider| (provider.name.as_str(), &provider.state))
        .collect();
    assert_eq!(
        states["refusing"],
        &OffersState::KeyRefused {
            key: "$K".to_owned()
        }
    );
    assert_eq!(
        states["keyless"],
        &OffersState::KeyMissing {
            key: "$NOT_SET".to_owned()
        }
    );
    assert_eq!(
        states["lmstudio"],
        &OffersState::NotRunning {
            address: "127.0.0.1:1".to_owned()
        }
    );
    assert!(matches!(states["gone"], OffersState::Unreachable { .. }));
    assert_eq!(states["unlisted"], &OffersState::FromConfig);
    let mine = offers
        .providers
        .iter()
        .find(|provider| provider.name == "unlisted")
        .map(|provider| provider.models.clone());
    assert_eq!(
        mine,
        Some(vec![OfferedModel::new("mine").with_featured(true)])
    );
}

#[tokio::test]
async fn a_refresh_asks_again_and_a_slow_first_list_is_not_waited_for() {
    let slow = serve(
        vec![(200, json!({"data": [{"id": "late"}]}))],
        FIRST_LIST + Duration::from_secs(1),
    )
    .await;
    let quick = serve(
        vec![
            (200, json!({"data": [{"id": "one"}]})),
            (200, json!({"data": [{"id": "two"}]})),
        ],
        Duration::ZERO,
    )
    .await;
    let config = json!({
        "model": {"default": "quick/one"},
        "providers": {
            "slow": {"base_url": slow, "api_key_env": "K"},
            "quick": {"base_url": quick, "api_key_env": "K"},
        }
    });
    let catalog = json!({"slow": {"models": {"known": dated("2026-01-01")}}});
    let (_dir, providers) = configured(&config, &catalog);

    let first = providers
        .offer(asked("quick/one", 0))
        .await
        .expect("offers");
    let slow = &first.providers[1];
    assert!(
        matches!(&slow.state, OffersState::Unreachable { why } if why.contains("in time")),
        "{slow:?}"
    );
    // The catalog's models are there meanwhile.
    assert_eq!(slow.models[0].id, "known");

    let mut again = asked("quick/one", 0);
    again.refresh = true;
    let second = providers.offer(again).await.expect("offers");
    let ids: Vec<&str> = second.providers[0]
        .models
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    assert_eq!(ids, ["two", "one"]);
}

#[test]
fn a_dated_copy_is_told_from_a_version() {
    let known = ["gpt-5", "opus-5"].map(str::to_owned).into();
    for copy in ["gpt-5-2025-08-07", "opus-5-20261201"] {
        assert!(is_dated_copy(copy, &known), "{copy}");
    }
    for own in [
        "gpt-5",
        "gpt-5-mini",
        "sonnet-20261201",
        "é",
        "gpt-5-2025-08-7x",
    ] {
        assert!(!is_dated_copy(own, &known), "{own}");
    }
}

#[test]
fn an_address_leaves_a_login_out() {
    assert_eq!(address("http://me:pw@127.0.0.1:1234/v1"), "127.0.0.1:1234");
    assert_eq!(address("https://host.example/v1"), "host.example");
    assert_eq!(address("nonsense"), "its address");
}

use std::io::{Read as _, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, Value, json};

use super::*;
use crate::assemble::tests::prepared_with;

fn structured() -> OpenOptions {
    OpenOptions::headless().with_output_schema(Map::new())
}

/// The model `p/m`, whose capabilities are `declared` for its provider and itself.
fn model(dir: &std::path::Path, provider: Option<Value>, model: Option<Value>) -> Prepared {
    let capabilities = |declared: Option<Value>| match declared {
        Some(params) => json!({"request_params": params}),
        None => json!({}),
    };
    let config = json!({
        "model": {"default": "p/m"},
        "providers": {"p": {
            "base_url": "https://api.example.test/v1",
            "api_key_env": "PATH",
            "capabilities": capabilities(provider),
            "models": {"m": {"capabilities": capabilities(model)}},
        }},
    });
    prepared_with(dir, &config.to_string())
}

/// What the catalog says about the same model.
fn catalog(structured_output: Option<bool>) -> String {
    let mut facts = json!({"limit": {"context": 1000}});
    if let Some(known) = structured_output {
        facts["structured_output"] = known.into();
    }
    json!({"p": {"models": {"m": facts}}}).to_string()
}

fn cataloged(mut prepared: Prepared, structured_output: Option<bool>) -> Prepared {
    prepared.config.catalog =
        servo_agent_core::ModelCatalog::from_catalog(&catalog(structured_output), 1)
            .expect("a catalog");
    prepared
}

#[test]
fn a_declaration_decides_before_the_catalog_does() {
    let dir = tempfile::tempdir().expect("temp");
    let yes = || Some(json!(["response_format"]));
    let no = || Some(json!(["seed"]));
    // The provider's declaration, the model's, the catalog's word, and the answer.
    let cases = [
        (yes(), None, Some(false), true),
        (no(), None, Some(true), false),
        (no(), yes(), None, true),
        (yes(), no(), Some(true), false),
        (None, None, Some(true), true),
        (None, None, Some(false), false),
        (None, None, None, false),
    ];
    for (provider, own, facts, accepted) in cases {
        let prepared = cataloged(model(dir.path(), provider.clone(), own.clone()), facts);
        assert_eq!(
            check(&prepared, &structured()).is_ok(),
            accepted,
            "{provider:?} {own:?} {facts:?}"
        );
    }
}

#[test]
fn a_refusal_says_what_is_known_and_how_to_declare_it() {
    let dir = tempfile::tempdir().expect("temp");
    let says = |facts| {
        let prepared = cataloged(model(dir.path(), None, None), facts);
        check(&prepared, &structured())
            .expect_err("refused")
            .message()
    };
    assert!(says(Some(false)).contains("p/m does not support structured output"));
    let unknown = says(None);
    assert!(unknown.contains("p/m is not known to support structured output"));
    assert!(unknown.contains("providers.p.models.m.capabilities.request_params"));
}

#[test]
fn a_run_without_a_schema_asks_nothing_of_the_model() {
    let dir = tempfile::tempdir().expect("temp");
    let prepared = cataloged(model(dir.path(), None, None), Some(false));
    assert!(check(&prepared, &OpenOptions::headless()).is_ok());
    assert!(!missing(&prepared, &OpenOptions::headless()));
}

/// A models.dev that answers every request with `body`, or with a failure.
fn models_dev(body: Option<String>) -> (String, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!(
        "http://{}/api.json",
        listener.local_addr().expect("an address")
    );
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("a request");
            count.fetch_add(1, Ordering::SeqCst);
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).expect("a request");
            let (status, body) = match &body {
                Some(body) => (200, body.as_str()),
                None => (500, ""),
            };
            write!(
                stream,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .expect("a reply");
        }
    });
    (url, asked)
}

/// `prepared` as [`informed`] leaves it, prepared again from the cache it wrote.
async fn after_asking(mut prepared: Prepared, url: &str, open: OpenOptions) -> (Prepared, bool) {
    prepared
        .env
        .insert("SERVO_MODELS_DEV_URL".to_owned(), url.to_owned());
    let home = prepared.home.clone().expect("a home");
    let dir = prepared.cwd.clone();
    tokio::task::spawn_blocking(move || {
        let mut again = false;
        let told = informed(prepared, &open, || {
            again = true;
            let mut fresh = model(&dir, None, None);
            fresh.config.catalog = servo_agent_core::ModelCatalog::load(
                &servo_agent_core::ModelCatalog::cache_path(&home),
            );
            Ok(fresh)
        })
        .unwrap_or_else(|fail| panic!("{fail}"));
        (told, again)
    })
    .await
    .expect("joins")
}

#[tokio::test]
async fn the_first_run_waits_for_the_catalog_it_needs() {
    let dir = tempfile::tempdir().expect("temp");
    let (url, asked) = models_dev(Some(catalog(Some(true))));
    let (told, again) = after_asking(model(dir.path(), None, None), &url, structured()).await;
    assert!(again && check(&told, &structured()).is_ok());
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_catalog_that_cannot_be_fetched_leaves_the_model_unknown() {
    let dir = tempfile::tempdir().expect("temp");
    let (url, asked) = models_dev(None);
    let (told, again) = after_asking(model(dir.path(), None, None), &url, structured()).await;
    assert!(!again && check(&told, &structured()).is_err());
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn nothing_is_fetched_for_a_fact_that_is_stated_or_not_needed() {
    let dir = tempfile::tempdir().expect("temp");
    let (url, asked) = models_dev(Some(catalog(Some(true))));
    let stated = model(dir.path(), None, Some(json!(["seed"])));
    after_asking(stated, &url, structured()).await;
    after_asking(model(dir.path(), None, None), &url, OpenOptions::headless()).await;
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

/// A person sees prices in the session, so theirs waits, once and not for long.
#[tokio::test]
async fn a_first_session_with_a_person_waits_for_the_catalog() {
    let dir = tempfile::tempdir().expect("temp");
    let (url, asked) = models_dev(Some(catalog(None)));
    let open = OpenOptions::interactive;
    let (told, again) = after_asking(model(dir.path(), None, None), &url, open()).await;
    assert!(again && !told.config.catalog.is_empty());
    let (_, again) = after_asking(told, &url, open()).await;
    assert!(!again);
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_catalog_that_takes_too_long_is_not_waited_for() {
    let dir = tempfile::tempdir().expect("temp");
    let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}/", silent.local_addr().expect("an address"));
    let came = fetched(url, dir.path().join("c.json"), Duration::from_millis(50)).await;
    assert!(!came);
}

fn limited(limits: SpendLimits) -> OpenOptions {
    OpenOptions::headless().with_limits(limits)
}

fn costing(micros: u64) -> OpenOptions {
    limited(SpendLimits::default().with_cost_micros(Some(micros)))
}

#[test]
fn a_cost_limit_needs_a_known_price_and_a_free_model_has_one() {
    let dir = tempfile::tempdir().expect("temp");
    let unpriced = model(dir.path(), None, None);
    let refused = check(&unpriced, &costing(1))
        .expect_err("refused")
        .message();
    assert!(refused.contains("p/m has no known price"), "{refused}");
    assert!(refused.contains("models/#pricing"), "{refused}");
    assert!(missing(&unpriced, &costing(1)));
    let counts = SpendLimits::default()
        .with_requests(Some(1))
        .with_tokens(Some(1));
    assert!(check(&unpriced, &limited(counts)).is_ok());
    assert!(!missing(&unpriced, &limited(counts)));

    let config = json!({
        "model": {"default": "p/m"},
        "providers": {"p": {
            "base_url": "https://api.example.test/v1",
            "api_key_env": "PATH",
            "pricing": {"input_per_mtok": 0, "output_per_mtok": 0},
        }},
    });
    let free = prepared_with(dir.path(), &config.to_string());
    assert!(check(&free, &costing(1)).is_ok());

    let config = json!({"model": {"default": "p/m"}, "providers": {"p": {"preset": "ollama"}}});
    let local = prepared_with(dir.path(), &config.to_string());
    assert!(check(&local, &costing(1)).is_ok());
    assert!(!missing(&local, &costing(1)), "it waits for no catalog");
}

#[test]
fn a_limit_is_refused_by_its_flag_when_the_budgeting_plugin_is_off() {
    let dir = tempfile::tempdir().expect("temp");
    let config = json!({
        "model": {"default": "p/m"},
        "providers": {"p": {"base_url": "https://api.example.test/v1", "api_key_env": "PATH"}},
        "budgeting": {"disabled": true},
    });
    let off = prepared_with(dir.path(), &config.to_string());
    let none = SpendLimits::default();
    for (limits, flag) in [
        (none.with_requests(Some(1)), "--max-requests"),
        (none.with_tokens(Some(1)), "--max-tokens"),
        (none.with_cost_micros(Some(1)), "--max-cost"),
    ] {
        let refused = check(&off, &limited(limits))
            .expect_err("refused")
            .message();
        assert!(
            refused.contains(&format!("{flag} cannot be used")),
            "{refused}"
        );
        assert!(refused.contains("budgeting plugin"), "{refused}");
    }
    assert!(check(&off, &OpenOptions::headless()).is_ok());
}

/// It would go to the provider and stay in the log.
#[test]
fn a_schema_with_a_secret_is_refused_without_showing_it() {
    let dir = tempfile::tempdir().expect("temp");
    let prepared = model(dir.path(), Some(json!(["response_format"])), None);
    let open = |default: &str| {
        let schema = json!({"properties": {"key": {"default": default}}});
        OpenOptions::headless().with_output_schema(schema.as_object().expect("one").clone())
    };
    assert!(check(&prepared, &open("a word")).is_ok());
    let secret = format!("ghp_{}", "a1B2".repeat(9));
    let refused = check(&prepared, &open(&secret))
        .expect_err("refused")
        .message();
    assert!(refused.contains("a secret"), "{refused}");
    assert!(!refused.contains(&secret), "{refused}");
}

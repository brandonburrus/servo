use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use servo_agent_plugin_sdk::{
    Error, ListedModel, ModelListFormat, Provider, ProviderEndpoint, ProviderFactory, Result,
    SecretEntry, SecretStore, SecretValue,
};

use crate::config::{KeySource, Sources, load};
use crate::session::Providers;

use futures::StreamExt;
use servo_agent_plugin_sdk::{CallId, ModelDelta, TextDelta};

use super::{
    ChatCompletionsFactory, ConfiguredProviders, MAX_REPLY_BYTES, MAX_REPLY_TOOL_CALLS,
    bounded_reply, is_loopback_url, resolve_key,
};

#[derive(Default)]
struct MemoryStore {
    entries: Mutex<BTreeMap<String, String>>,
    gets: std::sync::atomic::AtomicUsize,
}

impl MemoryStore {
    fn with(name: &str, value: &str) -> Self {
        Self {
            entries: Mutex::new(BTreeMap::from([(name.to_owned(), value.to_owned())])),
            gets: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl SecretStore for MemoryStore {
    fn id(&self) -> &'static str {
        "memory"
    }

    fn get(&self, name: &str) -> Result<Option<SecretValue>> {
        self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(self
            .entries
            .lock()
            .expect("store lock")
            .get(name)
            .map(SecretValue::new))
    }

    fn set(&self, name: &str, value: &SecretValue) -> Result<()> {
        self.entries
            .lock()
            .expect("store lock")
            .insert(name.to_owned(), value.expose_secret().to_owned());
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<bool> {
        Ok(self
            .entries
            .lock()
            .expect("store lock")
            .remove(name)
            .is_some())
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        Ok(self
            .entries
            .lock()
            .expect("store lock")
            .keys()
            .cloned()
            .map(SecretEntry::new)
            .collect())
    }
}

/// What `waited` comes to, which is not a wait for a prompt that nobody answers.
async fn soon<T>(waited: impl Future<Output = T>) -> T {
    let done = tokio::time::timeout(Duration::from_secs(20), waited).await;
    done.expect("nothing else has to be answered")
}

/// Answers the prompts of a [`Keychain`], each with the key or with a refusal.
pub(crate) type Owner = Sender<Option<&'static str>>;

/// A store that asks its owner, who is the test, before it gives a secret out.
pub(crate) struct Keychain {
    prompts: AtomicUsize,
    /// Whether one of them is on screen.
    stands: AtomicBool,
    answers: Mutex<Receiver<Option<&'static str>>>,
}

impl Keychain {
    /// The store, and what answers its prompts: with the secret, or with a refusal.
    pub(crate) fn locked() -> (Arc<Self>, Owner) {
        let (owner, answers) = std::sync::mpsc::channel();
        let keychain = Arc::new(Self {
            prompts: AtomicUsize::new(0),
            stands: AtomicBool::new(false),
            answers: Mutex::new(answers),
        });
        (keychain, owner)
    }

    pub(crate) fn prompts(&self) -> usize {
        self.prompts.load(Ordering::SeqCst)
    }

    pub(crate) fn stands(&self) -> bool {
        self.stands.load(Ordering::SeqCst)
    }

    /// Wait for the owner to have been asked `times` times.
    pub(crate) async fn asked(&self, times: usize) {
        let asked = async {
            while self.prompts() < times {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        soon(asked).await;
    }
}

impl SecretStore for Keychain {
    fn id(&self) -> &'static str {
        "keychain"
    }

    fn get(&self, _: &str) -> Result<Option<SecretValue>> {
        self.prompts.fetch_add(1, Ordering::SeqCst);
        self.stands.store(true, Ordering::SeqCst);
        let answer = self.answers.lock().expect("one read at a time").recv();
        self.stands.store(false, Ordering::SeqCst);
        match answer {
            Ok(Some(secret)) => Ok(Some(SecretValue::new(secret))),
            _ => Err(Error::Secret {
                problem: "the keychain refused".to_owned(),
                hint: "unlock it".to_owned(),
            }),
        }
    }

    fn set(&self, _: &str, _: &SecretValue) -> Result<()> {
        Ok(())
    }

    fn remove(&self, _: &str) -> Result<bool> {
        Ok(false)
    }

    fn list(&self) -> Result<Vec<SecretEntry>> {
        Ok(Vec::new())
    }
}

#[test]
fn a_secret_source_reads_the_named_entry_and_never_prints_its_value() {
    let endpoint = load(
        &Sources::new(std::env::temp_dir()).with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
        Some("local/qwen3"),
    )
    .expect("loads")
    .endpoint;
    assert_eq!(endpoint.key, KeySource::Secret("provider/local".to_owned()));

    let store = MemoryStore::with("provider/local", "sk-from-keychain");
    let key = resolve_key(&endpoint, &BTreeMap::new(), Some(&store)).expect("found");
    assert_eq!(key.expose_secret(), "sk-from-keychain");
    assert_eq!(format!("{key:?}"), "<redacted>");

    let missing = MemoryStore::default();
    let error = resolve_key(&endpoint, &BTreeMap::new(), Some(&missing)).unwrap_err();
    assert!(error.to_string().contains("provider/local"), "{error}");
    assert!(!error.to_string().contains("sk-from-keychain"));
}

#[test]
fn a_secret_source_without_a_store_names_the_plugin() {
    let endpoint = load(
        &Sources::new(std::env::temp_dir()).with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
        Some("local/qwen3"),
    )
    .expect("loads")
    .endpoint;
    let error = resolve_key(&endpoint, &BTreeMap::new(), None).unwrap_err();
    let Error::Secret { problem, hint } = error else {
        panic!("expected a secret error");
    };
    assert!(problem.contains("no secret store"), "{problem}");
    assert!(hint.contains("secrets"), "{hint}");
}

#[test]
fn a_model_switch_resolves_a_keychain_backed_provider() {
    let mut sources = Sources::new(std::env::temp_dir());
    sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
    let config = load(&sources, Some("local/qwen3")).expect("loads");
    let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::with("provider/local", "k"));
    let providers = ConfiguredProviders::new(config, sources.env, Some(store))
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    let (_, choice, _) = providers
        .resolve("local/qwen3")
        .expect("the stored key is found");
    assert_eq!(choice.model, "qwen3");
}

#[test]
fn a_switch_to_a_decision_model_is_refused_by_what_it_is() {
    let dir = tempfile::tempdir().expect("temp dir");
    let user = dir.path().join("config.json");
    std::fs::write(
        &user,
        r#"{"model": {"default": "main/big"}, "providers": {
            "main": {"base_url": "http://127.0.0.1:1/v1", "api_key_env": "K"},
            "jev": {"base_url": "http://127.0.0.1:1/v1", "api_key_env": "K",
                    "api": "systemone"}}}"#,
    )
    .expect("write");
    let sources = Sources::new(dir.path().to_owned())
        .with_user_config(user)
        .with_env("K", "sk-test");
    let config = load(&sources, None).expect("loads");
    let providers = ConfiguredProviders::new(config, sources.env, None)
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    let refused = providers.resolve("jev/jev-1.13").err().expect("refused");
    assert!(
        refused
            .to_string()
            .contains("jev/jev-1.13 is a decision model"),
        "{refused}"
    );
}

/// The levels come from config, so a switch reports them whichever factory
/// serves the endpoint's api.
#[test]
fn a_switch_through_a_plugin_factory_reports_the_declared_levels() {
    struct PluginDialect;
    impl ProviderFactory for PluginDialect {
        fn api(&self) -> &str {
            "plugin_dialect"
        }

        fn create(&self, _: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
            ChatCompletionsFactory.create(&ProviderEndpoint::new(self.api()), model)
        }
    }

    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{
                "model": {"default": "mine/m"},
                "providers": {"mine": {
                    "api": "plugin_dialect",
                    "base_url": "http://127.0.0.1:1/v1",
                    "api_key_env": "K",
                    "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                    "models": {"m": {"default_reasoning_effort": "high"}}
                }}
            }"#,
    )
    .expect("write the config");
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("K", "k");
    let config = load(&sources, None).expect("loads");
    let providers = ConfiguredProviders::new(config, sources.env, None)
        .with_factories([Arc::new(PluginDialect) as Arc<dyn ProviderFactory>]);

    let (_, choice, reasoning) = providers.resolve("mine/m").expect("resolves");

    assert_eq!(choice.api, "plugin_dialect");
    assert_eq!(reasoning.supported.len(), 2);
    assert_eq!(reasoning.default.expect("a default").as_str(), "high");
}

/// The window a host reports for the summarizer is the summarizer model's own,
/// the default model's when none is named, and unknown when nothing says.
#[test]
fn the_summarizer_window_is_that_of_the_model_the_role_resolves_to() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.json");
    for (summarizer, expected) in [
        ("", Some(200_000)),
        (r#", "summarizer": "mine/small""#, Some(32_000)),
        (r#", "summarizer": "mine/unsized""#, None),
    ] {
        std::fs::write(
            &path,
            format!(
                r#"{{"model": {{"default": "mine/big"{summarizer}}}, "providers": {{
                    "mine": {{"api": "chat_completions", "base_url": "http://one.test/v1",
                        "api_key_env": "K", "models": {{
                            "big": {{"context_window": 200000}},
                            "small": {{"context_window": 32000}}
                        }}}}
                }}}}"#
            ),
        )
        .expect("write the config");
        let sources = Sources::new(dir.path())
            .with_user_config(path.clone())
            .with_env("K", "k");
        let config = load(&sources, None).expect("loads");
        let host = ConfiguredProviders::new(config, sources.env, None)
            .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);

        assert_eq!(host.summarizer_window(), expected, "{summarizer}");
    }
}

/// The summarizer role is built the way the default is when nothing sets it
/// apart, and keeps its own endpoint when it sits on another provider.
#[test]
fn the_summarizer_is_the_default_model_unless_the_config_names_one() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let write = |name: &str, body: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, body).expect("write the config");
        path
    };
    let providers = r#""providers": {
            "mine": {"api": "chat_completions", "base_url": "http://one.test/v1", "api_key_env": "K"},
            "other": {"api": "chat_completions", "base_url": "http://two.test/v1", "api_key_env": "K"}
        }"#;
    for (summarizer, expected) in [
        ("", ("mine", "big")),
        (r#", "summarizer": "mine/small""#, ("mine", "small")),
        (r#", "summarizer": "other/tiny""#, ("other", "tiny")),
    ] {
        let path = write(
            "config.json",
            &format!(r#"{{"model": {{"default": "mine/big"{summarizer}}}, {providers}}}"#),
        );
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("K", "k");
        let config = load(&sources, None).expect("loads");
        let host = ConfiguredProviders::new(config, sources.env, None)
            .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);

        let (_, choice, _) = host.resolve_summarizer().expect("resolves");

        assert_eq!((choice.provider.as_str(), choice.model.as_str()), expected);
    }
}

#[tokio::test]
async fn a_model_switch_without_the_secret_reports_it_without_a_value() {
    let mut sources = Sources::new(std::env::temp_dir());
    sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
    let config = load(&sources, Some("local/qwen3")).expect("loads");
    let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
    let providers = ConfiguredProviders::new(config, sources.env, Some(store))
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    let (provider, _, _) = providers.resolve("local/qwen3").expect("resolves lazily");
    let error = provider
        .prepare()
        .await
        .expect_err("an empty store has no key");
    assert!(error.to_string().contains("provider/local"), "{error}");
}

const KEY_VAR: &str = "SERVO_TEST_SWITCH_KEY";

/// A config resolved from `env` alone, with its endpoint on `local`.
fn providers(env: &[(&str, &str)]) -> ConfiguredProviders {
    let mut sources = Sources::new(std::env::temp_dir());
    for (name, value) in env {
        sources = sources.with_env(name, value);
    }
    let config = load(&sources, Some("local/qwen3")).expect("the environment defines an endpoint");
    ConfiguredProviders::new(config, sources.env, None)
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>])
}

/// The key a switch sends is the one the table was built against. Reading it
/// from the process again would send a key the switch never checked, or fail
/// on a variable startup had no use for.
#[test]
fn a_switch_sends_the_key_its_environment_holds() {
    let providers = providers(&[
        ("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
        ("SERVO_API_KEY_ENV", KEY_VAR),
        (KEY_VAR, "from-the-snapshot"),
    ]);

    let (_, choice, _) = providers
        .resolve("local/qwen3")
        .expect("the snapshot's key is enough, though the process has none");

    assert_eq!(choice.model, "qwen3");
}

/// Redaction metadata covers headers and an environment key without reading
/// the keychain. A stored key reaches the redactor only when preparation
/// resolves it.
#[tokio::test]
async fn redaction_values_cover_environment_and_stored_keys() {
    let env_providers = providers(&[
        ("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
        ("SERVO_API_KEY_ENV", KEY_VAR),
        (KEY_VAR, "sk-from-env"),
    ]);
    let values = env_providers.redaction_values("local/qwen3");
    assert!(
        !values.contains(&"http://127.0.0.1:1/v1".to_owned()),
        "the endpoint URL is diagnostic context, not a credential: {values:?}"
    );
    assert!(values.contains(&"sk-from-env".to_owned()), "{values:?}");

    let mut sources = Sources::new(std::env::temp_dir());
    sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
    let config = load(&sources, Some("local/qwen3")).expect("loads");
    let store = Arc::new(MemoryStore::with("provider/local", "sk-stored"));
    let stored = ConfiguredProviders::new(
        config,
        sources.env,
        Some(Arc::clone(&store) as Arc<dyn SecretStore>),
    )
    .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    let values = stored.redaction_values("local/qwen3");
    assert!(!values.contains(&"sk-stored".to_owned()), "{values:?}");
    assert_eq!(store.gets.load(std::sync::atomic::Ordering::SeqCst), 0);

    stored
        .lazy_primary()
        .expect("a lazy provider")
        .prepare()
        .await
        .expect("the stored key resolves");
    assert!(
        stored
            .redaction()
            .known_values()
            .contains(&"sk-stored".to_owned())
    );
}

#[tokio::test]
async fn resolving_for_redaction_reads_a_stored_key_once() {
    let mut sources = Sources::new(std::env::temp_dir());
    sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
    let config = load(&sources, Some("local/qwen3")).expect("loads");
    let store = Arc::new(MemoryStore::with("provider/local", "sk-stored"));
    let providers = ConfiguredProviders::new(
        config,
        sources.env,
        Some(Arc::clone(&store) as Arc<dyn SecretStore>),
    )
    .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);

    let (provider, choice, _, values) = providers
        .resolve_with_redaction("local/qwen3")
        .expect("resolves without the stored key");

    assert_eq!(choice.model, "qwen3");
    assert!(!values.contains(&"sk-stored".to_owned()), "{values:?}");
    assert_eq!(store.gets.load(std::sync::atomic::Ordering::SeqCst), 0);
    provider.prepare().await.expect("the stored key resolves");
    provider
        .prepare()
        .await
        .expect("a prepared provider needs no second lookup");
    assert_eq!(
        store.gets.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "redaction reuses the key resolved for the provider"
    );
}

/// The table holds the environment the keys came from, and it reaches a
/// formatter through `SessionSettings`: the values must not come with it.
#[test]
fn a_provider_table_prints_its_variable_names_and_not_their_values() {
    let providers = providers(&[
        ("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
        ("SERVO_API_KEY_ENV", KEY_VAR),
        (KEY_VAR, "sk-a-secret"),
    ]);

    let printed = format!("{providers:?}");

    assert!(!printed.contains("sk-a-secret"), "{printed}");
    assert!(printed.contains("variables"), "{printed}");
}

/// A factory that says everything it was handed when it cannot start, the
/// way an SDK that formats its whole client options would.
struct Leaking;

impl ProviderFactory for Leaking {
    fn api(&self) -> &str {
        "leaking"
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        Err(Error::Invalid(format!(
            "cannot start {model} with key={:?} headers={:?} extra={:?} url={:?}",
            endpoint.api_key, endpoint.headers, endpoint.extra_body, endpoint.base_url
        )))
    }
}

fn leaked(endpoint: &ProviderEndpoint) -> String {
    super::create_provider(&Leaking, endpoint, "qwen3")
        .err()
        .expect("the factory refuses")
        .to_string()
}

/// A factory that refuses with a fixed error, to pin how that error is worded
/// once it is wrapped.
struct Refusing(fn() -> Error);

impl ProviderFactory for Refusing {
    fn api(&self) -> &str {
        "refusing"
    }

    fn create(&self, _: &ProviderEndpoint, _: &str) -> Result<Arc<dyn Provider>> {
        Err((self.0)())
    }
}

fn refused(error: fn() -> Error) -> String {
    super::create_provider(
        &Refusing(error),
        &ProviderEndpoint::new("refusing"),
        "qwen3",
    )
    .err()
    .expect("the factory refuses")
    .to_string()
}

#[test]
fn a_factory_refusal_is_prefixed_once() {
    let said = refused(|| Error::Invalid("n asks for 3 answers".to_owned()));

    assert_eq!(said, "Invalid: n asks for 3 answers");
}

#[test]
fn a_factory_failure_that_is_not_a_refusal_is_still_reported_as_one() {
    let said = refused(|| Error::Other("could not build the http client".to_owned()));

    assert_eq!(said, "Invalid: could not build the http client");
}

#[test]
fn a_factory_that_starts_hands_back_its_provider() {
    let mut endpoint = ProviderEndpoint::new("chat_completions");
    endpoint.api_key = Some("sk-live".to_owned());
    super::create_provider(&ChatCompletionsFactory, &endpoint, "qwen3").expect("starts");
}

#[test]
fn a_factory_error_does_not_carry_the_credentials_it_was_handed() {
    let mut endpoint = ProviderEndpoint::new("leaking");
    endpoint.api_key = Some("sk-key-12345".to_owned());
    endpoint.headers = BTreeMap::from([
        ("authorization".to_owned(), "Bearer sk-key-12345".to_owned()),
        ("x-token".to_owned(), "header-secret".to_owned()),
    ]);
    endpoint.extra_body = serde_json::json!({"auth": {"tokens": ["body-secret-token"]}})
        .as_object()
        .expect("an object")
        .clone();
    endpoint.base_url = Some(
        "https://user:url-password@gateway.example/v1?api-key=query-secret#fragment-secret"
            .to_owned(),
    );

    let said = leaked(&endpoint);

    for secret in [
        "sk-key-12345",
        "header-secret",
        "body-secret-token",
        "url-password",
        "query-secret",
        "fragment-secret",
    ] {
        assert!(!said.contains(secret), "{secret} leaked: {said}");
    }
    // What identifies the failure is still there to act on.
    assert!(said.contains("cannot start qwen3"), "{said}");
    assert!(
        said.contains("https://[redacted]@gateway.example/v1?[redacted]"),
        "{said}"
    );
    assert!(!said.contains("Bearer [redacted]"), "{said}");
}

/// OpenCode goes by the conversation to find its cache, and its subscription refuses a
/// request that names none.
#[test]
fn a_provider_that_asks_which_conversation_it_is_gets_told() {
    let mut endpoint = crate::config::Endpoint {
        api: "messages".to_owned(),
        base_url: "https://opencode.ai/inference/go/anthropic/v1".to_owned(),
        extra_body: serde_json::Map::new(),
        headers: BTreeMap::new(),
        key: KeySource::Unneeded,
    };
    let key = SecretValue::new("k");
    let sent = |endpoint: &crate::config::Endpoint| {
        let wire = crate::provider::wire_endpoint(endpoint, &key, "ses_1");
        wire.headers.get("x-opencode-session").cloned()
    };
    assert_eq!(sent(&endpoint).as_deref(), Some("ses_1"));
    let own = ("x-opencode-session".to_owned(), "mine".to_owned());
    endpoint.headers.extend([own]);
    assert_eq!(sent(&endpoint).as_deref(), Some("mine"));
    endpoint.headers.clear();
    endpoint.base_url = "https://opencode.ai/inference/anthropic/v1".to_owned();
    assert_eq!(sent(&endpoint).as_deref(), Some("ses_1"));
    endpoint.base_url = "https://api.anthropic.com/v1".to_owned();
    assert_eq!(sent(&endpoint), None);
}

#[test]
fn short_header_and_body_values_are_left_readable() {
    let mut endpoint = ProviderEndpoint::new("leaking");
    // A key is always scrubbed, however short it is.
    endpoint.api_key = Some("k-9".to_owned());
    endpoint.headers = BTreeMap::from([("x-api-version".to_owned(), "1".to_owned())]);
    endpoint.extra_body = serde_json::json!({"effort": "low"})
        .as_object()
        .expect("an object")
        .clone();

    let said = leaked(&endpoint);

    assert!(!said.contains("k-9"), "{said}");
    assert!(said.contains("\"1\""), "{said}");
    assert!(said.contains("low"), "{said}");
}

#[tokio::test]
async fn a_failed_model_switch_does_not_print_the_key_the_factory_echoed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let user = dir.path().join("config.json");
    std::fs::write(
        &user,
        r#"{"providers": {"local": {
                "api": "leaking",
                "base_url": "http://127.0.0.1:1/v1",
                "api_key_env": "LOCAL_KEY"
            }}}"#,
    )
    .expect("write");
    let config = load(
        &Sources::new(dir.path())
            .with_user_config(user)
            .with_env("LOCAL_KEY", "sk-switch-secret"),
        Some("local/qwen3"),
    )
    .expect("loads");
    let env = BTreeMap::from([("LOCAL_KEY".to_owned(), "sk-switch-secret".to_owned())]);
    let providers = ConfiguredProviders::new(config, env, None)
        .with_factories([Arc::new(Leaking) as Arc<dyn ProviderFactory>]);

    let (provider, _, _) = providers.resolve("local/qwen3").expect("resolves lazily");
    let error = provider.prepare().await.expect_err("the factory refuses");

    assert!(!error.to_string().contains("sk-switch-secret"), "{error}");
    assert!(error.to_string().contains("cannot start qwen3"), "{error}");
    assert!(error.to_string().contains("could not be set up"), "{error}");
}

/// An answer-discarding knob needs no credential to refuse, so the lazy path
/// refuses it at startup and at a model switch, not at the first request.
#[test]
fn a_body_that_asks_for_a_discarded_answer_is_refused_before_any_key_is_read() {
    let providers = |extra_body: serde_json::Value| {
        let dir = tempfile::tempdir().expect("temp dir");
        let user = dir.path().join("config.json");
        std::fs::write(
            &user,
            serde_json::json!({"providers": {"local": {
                "base_url": "http://127.0.0.1:1/v1",
                "api_key_secret": "provider/local",
                "extra_body": extra_body,
            }}})
            .to_string(),
        )
        .expect("write");
        let config = load(
            &Sources::new(dir.path()).with_user_config(user),
            Some("local/qwen3"),
        )
        .expect("loads");
        ConfiguredProviders::new(config, BTreeMap::new(), None)
            .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>])
    };

    let refused = providers(serde_json::json!({"n": 3}));
    for error in [
        refused.lazy_primary().err().expect("refused at startup"),
        refused
            .resolve("local/qwen3")
            .err()
            .expect("refused at a switch"),
    ] {
        assert!(
            error
                .to_string()
                .starts_with("Invalid: n asks for 3 answers"),
            "{error}"
        );
    }

    let allowed = providers(serde_json::json!({"n": 1}));
    allowed.lazy_primary().expect("one answer is what is read");
    allowed.resolve("local/qwen3").expect("and at a switch");
}

/// The summarizer is offered no tool, and an endpoint refuses a tool knob without
/// one. The session's own requests keep what the endpoint is configured with.
#[tokio::test]
async fn the_summarizer_is_not_sent_the_tool_knobs_its_endpoint_sets() {
    let dir = tempfile::tempdir().expect("temp dir");
    let user = dir.path().join("config.json");
    std::fs::write(
        &user,
        serde_json::json!({"providers": {"local": {
            "base_url": "http://127.0.0.1:1/v1",
            "api_key_env": "K",
            "extra_body": {
                "tool_choice": "required",
                "parallel_tool_calls": true,
                "route": "fast",
            },
        }}})
        .to_string(),
    )
    .expect("write");
    let sources = Sources::new(dir.path())
        .with_user_config(user)
        .with_env("K", "k");
    let config = load(&sources, Some("local/qwen3")).expect("loads");
    let host = ConfiguredProviders::new(config, sources.env, None)
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    let request = servo_agent_plugin_sdk::ModelRequest::new(
        "sum up".to_owned(),
        vec![servo_agent_plugin_sdk::Message::user("the work".to_owned())],
        Vec::new(),
        serde_json::Map::new(),
        None,
        false,
        servo_agent_plugin_sdk::Media::default(),
    );

    for (provider, knobs) in [
        (host.resolve_summarizer().expect("resolves").0, false),
        (host.resolve("local/qwen3").expect("resolves").0, true),
    ] {
        provider.prepare().await.expect("ready");
        let wire = provider.encode(&request).expect("encodes");
        let body: serde_json::Value = serde_json::from_slice(&wire.body).expect("JSON");
        assert_eq!(body["route"], "fast");
        assert_eq!(body.get("tool_choice").is_some(), knobs, "{body}");
        assert_eq!(body.get("parallel_tool_calls").is_some(), knobs, "{body}");
    }
}

#[tokio::test]
async fn a_lazy_provider_does_not_read_the_store_until_first_use() {
    let mut sources = Sources::new(std::env::temp_dir());
    sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
    let config = load(&sources, Some("local/qwen3")).expect("loads");
    let store = Arc::new(MemoryStore::with("provider/local", "sk-lazy"));
    let providers = ConfiguredProviders::new(
        config,
        sources.env,
        Some(Arc::clone(&store) as Arc<dyn SecretStore>),
    )
    .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);

    let provider = providers.lazy_primary().expect("a lazy provider");
    assert_eq!(provider.id(), "chat_completions");
    assert!(provider.known_encoder_version().is_some());
    assert_eq!(
        store.gets.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "constructing a lazy provider must not read the keychain"
    );
    assert!(
        !providers
            .redaction()
            .known_values()
            .contains(&"sk-lazy".to_owned()),
        "an unresolved key is not yet known to the redactor"
    );

    provider
        .accepts_reasoning_effort(
            &servo_agent_plugin_sdk::ReasoningEffort::parse("high").expect("effort"),
        )
        .expect("checking an effort needs no key");
    assert_eq!(
        store.gets.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "validating an effort must not read the keychain"
    );

    provider.prepare().await.expect("the stored key resolves");
    assert_eq!(store.gets.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(
        providers
            .redaction()
            .known_values()
            .contains(&"sk-lazy".to_owned())
    );

    provider
        .accepts_reasoning_effort(
            &servo_agent_plugin_sdk::ReasoningEffort::parse("low").expect("effort"),
        )
        .expect("the resolved provider validates the effort");
    assert_eq!(
        store.gets.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "a prepared provider needs no second lookup"
    );
    assert!(
        provider.encoder_version() > 0,
        "the resolved provider reports its encoder version"
    );
}

#[tokio::test]
async fn a_failed_preparation_is_retried_after_the_key_becomes_available() {
    let mut sources = Sources::new(std::env::temp_dir());
    sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
    let config = load(&sources, Some("local/qwen3")).expect("loads");
    let store = Arc::new(MemoryStore::default());
    let providers = ConfiguredProviders::new(
        config,
        sources.env,
        Some(Arc::clone(&store) as Arc<dyn SecretStore>),
    )
    .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    let provider = providers.lazy_primary().expect("a lazy provider");

    let error = provider
        .prepare()
        .await
        .expect_err("the empty store cannot resolve the key");
    assert!(error.to_string().contains("provider/local"), "{error}");
    assert_eq!(store.gets.load(std::sync::atomic::Ordering::SeqCst), 1);

    store
        .set(
            "provider/local",
            &servo_agent_plugin_sdk::SecretValue::new("sk-later"),
        )
        .expect("store the key");
    provider
        .prepare()
        .await
        .expect("a failed lookup is retried after the key is stored");
    assert_eq!(store.gets.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(
        providers
            .redaction()
            .known_values()
            .contains(&"sk-later".to_owned())
    );
}

const KEY: &str = "correct horse battery staple";

/// A provider whose key is in a keychain that is locked.
fn behind_a_keychain() -> (Arc<dyn Provider>, ConfiguredProviders, Arc<Keychain>, Owner) {
    let sources =
        Sources::new(std::env::temp_dir()).with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
    let config = load(&sources, Some("local/qwen3")).expect("loads");
    let (keychain, owner) = Keychain::locked();
    let store = Arc::clone(&keychain) as Arc<dyn SecretStore>;
    let providers = ConfiguredProviders::new(config, sources.env, Some(store))
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    let provider = providers.lazy_primary().expect("a lazy provider");
    (provider, providers, keychain, owner)
}

fn knows_the_key(providers: &ConfiguredProviders) -> bool {
    let known = providers.redaction().known_values();
    known.iter().any(|value| value == KEY)
}

/// A turn that was interrupted waits no more, and the prompt it raised still stands: a
/// second one would ask for what the owner is about to give.
#[tokio::test]
async fn a_wait_for_the_key_joins_the_prompt_that_stands() {
    let (provider, providers, keychain, owner) = behind_a_keychain();
    assert!(provider.prepare().now_or_never().is_none(), "it waits");
    keychain.asked(1).await;
    let mut again = std::pin::pin!(provider.prepare());
    assert!(again.as_mut().now_or_never().is_none(), "so does this one");
    owner.send(Some(KEY)).expect("the prompt stands");
    soon(again).await.expect("it is unlocked");
    assert!(knows_the_key(&providers));
    soon(provider.prepare()).await.expect("it is known");
    assert_eq!(keychain.prompts(), 1);
}

#[tokio::test]
async fn a_key_that_is_read_after_the_last_wait_for_it_is_kept() {
    let (provider, providers, keychain, owner) = behind_a_keychain();
    assert!(provider.prepare().now_or_never().is_none(), "it waits");
    keychain.asked(1).await;
    owner.send(Some(KEY)).expect("the prompt stands");
    soon(async {
        while !knows_the_key(&providers) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await;
    soon(provider.prepare()).await.expect("it is known");
    assert_eq!(keychain.prompts(), 1);
}

/// An owner who refuses has answered everyone who waited, and is asked again by whoever
/// comes later.
#[tokio::test]
async fn a_refusal_is_for_all_who_waited_and_for_nobody_after() {
    let (provider, _, keychain, owner) = behind_a_keychain();
    let waited = async { tokio::join!(provider.prepare(), provider.prepare()) };
    let mut waited = std::pin::pin!(waited);
    assert!(waited.as_mut().now_or_never().is_none(), "both wait");
    keychain.asked(1).await;
    owner.send(None).expect("the prompt is answered");
    let (first, second) = soon(waited).await;
    let refused = first.expect_err("the user refused");
    assert!(refused.to_string().contains("refused"), "{refused}");
    assert_eq!(second.expect_err("so is this one"), refused);
    assert_eq!(keychain.prompts(), 1);

    owner.send(Some(KEY)).expect("the prompt is answered");
    soon(provider.prepare()).await.expect("it is unlocked");
    assert_eq!(keychain.prompts(), 2);
}

/// Nobody has heard a refusal that came after the last wait, so whoever comes later asks.
#[tokio::test]
async fn a_refusal_nobody_waited_for_is_forgotten() {
    let (provider, _, keychain, owner) = behind_a_keychain();
    assert!(provider.prepare().now_or_never().is_none(), "it waits");
    keychain.asked(1).await;
    owner.send(None).expect("the prompt is answered");
    owner.send(Some(KEY)).expect("so is the next one");
    // The refusal may still be on its way when the first of these asks.
    soon(async { while provider.prepare().await.is_err() {} }).await;
    assert_eq!(keychain.prompts(), 2);
}

const LOCAL_ENV: [(&str, &str); 3] = [
    ("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
    ("SERVO_API_KEY_ENV", KEY_VAR),
    (KEY_VAR, "from-the-snapshot"),
];

#[test]
fn an_api_no_enabled_plugin_implements_is_refused_naming_those_that_are() {
    let providers =
        providers(&LOCAL_ENV)
            .with_factories([Arc::new(Refusing(|| Error::Invalid("unused".to_owned())))
                as Arc<dyn ProviderFactory>]);

    assert_eq!(
        providers.factories().keys().collect::<Vec<_>>(),
        ["refusing"]
    );
    for error in [
        providers.lazy_primary().err(),
        providers.lazy_summarizer().err(),
    ] {
        let said = error.expect("no factory for the api").to_string();
        assert!(
            said.contains("chat_completions") && said.contains("registered: refusing"),
            "{said}"
        );
    }
}

#[tokio::test]
async fn a_lazy_provider_encodes_only_after_it_has_been_prepared() {
    let provider = providers(&LOCAL_ENV).lazy_primary().expect("a factory");
    let request = servo_agent_plugin_sdk::ModelRequest::new(
        "system".to_owned(),
        Vec::new(),
        servo_agent_plugin_sdk::ToolDefinition::bash(),
        serde_json::Map::new(),
        None,
        false,
        servo_agent_plugin_sdk::Media::default(),
    );

    let early = provider.encode(&request).expect_err("not prepared");
    assert!(early.to_string().contains("must be prepared"), "{early}");

    provider
        .prepare()
        .await
        .expect("the environment holds the key");
    provider.encode(&request).expect("prepared");
}

struct Panicking;

impl ProviderFactory for Panicking {
    fn api(&self) -> &str {
        crate::config::DEFAULT_API
    }

    fn create(&self, _: &ProviderEndpoint, _: &str) -> Result<Arc<dyn Provider>> {
        panic!("a factory bug")
    }
}

#[tokio::test]
async fn a_factory_that_panics_fails_the_preparation_instead_of_the_session() {
    let provider = providers(&LOCAL_ENV)
        .with_factories([Arc::new(Panicking) as Arc<dyn ProviderFactory>])
        .lazy_primary()
        .expect("a factory");

    let error = provider.prepare().await.expect_err("the factory panicked");

    assert!(error.to_string().contains("did not finish"), "{error}");
}

#[test]
fn a_supplied_redaction_boundary_learns_the_keys_of_the_configuration() {
    struct Replacing;
    impl servo_agent_plugin_sdk::Redactor for Replacing {
        fn id(&self) -> &'static str {
            "replacing"
        }

        fn redact(&self, text: &str, known: &[String]) -> servo_agent_plugin_sdk::Redaction {
            let mut out = text.to_owned();
            let mut count = 0;
            for value in known {
                count += out.matches(value.as_str()).count();
                out = out.replace(value.as_str(), "<key>");
            }
            servo_agent_plugin_sdk::Redaction::new(out, count)
        }
    }
    let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(Replacing)), None);
    assert_eq!(
        boundary.redact_text("from-the-snapshot"),
        "from-the-snapshot"
    );

    let _providers = providers(&LOCAL_ENV).with_redaction(boundary.clone());

    assert_eq!(boundary.redact_text("key=from-the-snapshot"), "key=<key>");
    assert!(boundary.withheld().contains(&KEY_VAR.to_owned()));
}

#[test]
fn a_selector_that_does_not_resolve_has_no_redaction_values() {
    use crate::session::Providers as _;

    let providers = providers(&LOCAL_ENV);

    assert!(providers.redaction_values("nonsense").is_empty());
    assert!(!providers.redaction_values("local/other").is_empty());
}

#[test]
fn data_google_stored_is_refused_before_the_first_request() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let resolve = |extra: &str| {
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"model": {{"default": "google/gemini"}}, "providers": {{"google": {{
                    "api": "generate_content", "base_url": "http://h.test/v1", "api_key_env": "K",
                    "extra_body": {extra}}}}}}}"#
            ),
        )
        .expect("write the config");
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("K", "k");
        let config = load(&sources, None).expect("loads");
        ConfiguredProviders::new(config, sources.env, None)
            .with_factories([Arc::new(super::GenerateContentFactory) as Arc<dyn ProviderFactory>])
            .resolve("google/gemini")
            .map(|(provider, _, _)| provider.id().to_owned())
    };
    assert_eq!(resolve("{}").expect("resolves"), "generate_content");
    let error = resolve(r#"{"cachedContent": "c"}"#).expect_err("refused");
    assert!(error.to_string().contains("cachedContent"), "{error}");
}

#[test]
fn what_interactions_would_store_is_refused_before_the_first_request() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let resolve = |extra: &str| {
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"model": {{"default": "google/gemini"}}, "providers": {{"google": {{
                    "api": "interactions", "base_url": "http://h.test/v1", "api_key_env": "K",
                    "extra_body": {extra}}}}}}}"#
            ),
        )
        .expect("write the config");
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("K", "k");
        let config = load(&sources, None).expect("loads");
        ConfiguredProviders::new(config, sources.env, None)
            .with_factories([Arc::new(super::InteractionsFactory) as Arc<dyn ProviderFactory>])
            .resolve("google/gemini")
            .map(|(provider, _, _)| provider.id().to_owned())
    };
    assert_eq!(resolve("{}").expect("resolves"), "interactions");
    let error = resolve(r#"{"store": true}"#).expect_err("refused");
    assert!(error.to_string().contains("store"), "{error}");
}

#[test]
fn a_parameter_the_messages_api_lacks_is_refused_before_the_first_request() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let resolve = |extra: &str| {
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"model": {{"default": "claude/opus"}}, "providers": {{"claude": {{
                    "api": "messages", "base_url": "http://h.test/v1", "api_key_env": "K",
                    "extra_body": {extra}}}}}}}"#
            ),
        )
        .expect("write the config");
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("K", "k");
        let config = load(&sources, None).expect("loads");
        ConfiguredProviders::new(config, sources.env, None)
            .with_factories([Arc::new(super::MessagesFactory) as Arc<dyn ProviderFactory>])
            .resolve("claude/opus")
            .map(|(provider, _, _)| provider.id().to_owned())
    };
    assert_eq!(resolve("{}").expect("resolves"), "messages");
    let error = resolve(r#"{"temperature": 0.2}"#).expect_err("refused");
    assert!(error.to_string().contains("temperature"), "{error}");
}

#[test]
fn a_forced_tool_call_a_claude_model_rejects_is_refused_before_the_first_request() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let resolve = |api: &str, model: &str, choice: &str| {
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"model": {{"default": "claude/{model}"}}, "providers": {{"claude": {{
                    "api": "{api}", "base_url": "http://h.test/v1", "api_key_env": "K",
                    "models": {{"{model}": {{"request": {{"tool_choice": "{choice}"}}}}}}}}}}}}"#
            ),
        )
        .expect("write the config");
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("K", "k");
        let config = load(&sources, None).expect("loads");
        let providers = ConfiguredProviders::new(config, sources.env, None).with_factories([
            Arc::new(super::MessagesFactory) as Arc<dyn ProviderFactory>,
            Arc::new(super::ChatCompletionsFactory),
        ]);
        let started = providers
            .lazy_primary()
            .map(|provider| provider.id().to_owned());
        let switched = providers
            .resolve(&format!("claude/{model}"))
            .map(|(provider, _, _)| provider.id().to_owned());
        assert_eq!(
            started.as_ref().map_err(ToString::to_string),
            switched.as_ref().map_err(ToString::to_string),
            "a session starts on a model exactly when it can switch to it"
        );
        started
    };
    let error = resolve("messages", "claude-opus-5-6", "required").expect_err("refused");
    let said = error.to_string();
    assert!(said.contains("claude-opus-5-6"), "{said}");
    assert!(said.contains("tool_choice"), "{said}");
    for (api, model, choice) in [
        ("messages", "claude-opus-5-6", "auto"),
        ("messages", "claude-haiku-5-5", "required"),
        // Another API's endpoint may take it, whatever the model is called there.
        ("chat_completions", "claude-opus-5-6", "required"),
    ] {
        assert_eq!(resolve(api, model, choice).expect("resolves"), api);
    }
}

#[test]
fn what_the_responses_api_would_store_is_refused_before_the_first_request() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let resolve = |extra: &str| {
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"model": {{"default": "gpt/sol"}}, "providers": {{"gpt": {{
                    "api": "responses", "base_url": "http://h.test/v1", "api_key_env": "K",
                    "extra_body": {extra}}}}}}}"#
            ),
        )
        .expect("write the config");
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("K", "k");
        let config = load(&sources, None).expect("loads");
        ConfiguredProviders::new(config, sources.env, None)
            .with_factories([Arc::new(super::ResponsesFactory) as Arc<dyn ProviderFactory>])
            .resolve("gpt/sol")
            .map(|(provider, _, _)| provider.id().to_owned())
    };
    assert_eq!(resolve("{}").expect("resolves"), "responses");
    let error = resolve(r#"{"store": true}"#).expect_err("refused");
    assert!(error.to_string().contains("store"), "{error}");
}

#[test]
fn only_googles_own_hosts_take_its_newer_response_format() {
    let takes = |url| super::takes_google_response_format("generate_content", url);
    for url in [
        "https://googleapis.com/v1",
        "https://generativelanguage.googleapis.com/v1beta",
        "https://GenerativeLanguage.GoogleAPIs.com/v1beta",
        "https://us-central1-aiplatform.googleapis.com/v1",
    ] {
        assert!(takes(url), "{url}");
    }
    for url in [
        "https://gateway.example.com/gemini/v1beta",
        "https://googleapis.com.example.com/v1",
        "https://notgoogleapis.com/v1",
        "https://googleapis.com@example.com/v1",
        "https://example.com/googleapis.com",
        "http://127.0.0.1:4000/v1",
        "not a url",
    ] {
        assert!(!takes(url), "{url}");
    }
    assert!(!super::takes_google_response_format(
        "chat_completions",
        "https://generativelanguage.googleapis.com/v1beta/openai"
    ));
}

#[test]
fn a_switched_model_takes_the_response_format_of_the_address_it_is_sent_to() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"model": {"default": "local/qwen"}, "providers": {
            "local": {"base_url": "http://h.test/v1", "api_key_env": "K"},
            "google": {"api": "generate_content", "api_key_env": "K",
                "base_url": "https://generativelanguage.googleapis.com/v1beta"}
        }}"#,
    )
    .expect("write the config");
    let newer = |env: &[(&str, &str)]| {
        let mut sources = Sources::new(dir.path())
            .with_user_config(path.clone())
            .with_env("K", "k");
        for (name, value) in env {
            sources = sources.with_env(name, value);
        }
        let config = load(&sources, None).expect("loads");
        let (_, _, reasoning) = ConfiguredProviders::new(config, sources.env, None)
            .with_factories([
                Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>,
                Arc::new(super::GenerateContentFactory) as Arc<dyn ProviderFactory>,
            ])
            .resolve("google/gemini")
            .expect("resolves");
        reasoning.dialect.google_response_format
    };
    assert!(newer(&[]));
    // The variable describes the default's provider, which this one is not.
    assert!(newer(&[("SERVO_BASE_URL", "http://gateway.test/v1")]));
    assert!(!newer(&[
        ("SERVO_MODEL", "google/gemini"),
        ("SERVO_BASE_URL", "http://gateway.test/v1"),
    ]));
}

/// A plugin's provider that answers for its models without a network.
struct Lists(std::sync::atomic::AtomicUsize);

#[async_trait::async_trait]
impl ProviderFactory for Lists {
    fn api(&self) -> &str {
        "lists"
    }

    fn create(&self, _: &ProviderEndpoint, _: &str) -> Result<Arc<dyn Provider>> {
        Err(Error::Invalid("nothing is sent here".to_owned()))
    }

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
        _: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        let asked = self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let key = endpoint.api_key.clone().expect("the key is read first");
        match asked {
            0 => Ok(Some(vec![
                ListedModel::new("one"),
                ListedModel::new(format!("bad-{key}")),
            ])),
            1 => Err(Error::Other(format!("refused {key}"))),
            _ => Ok(None),
        }
    }
}

#[tokio::test]
async fn a_providers_list_is_kept_until_it_is_asked_for_again() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"model": {"default": "p/one"}, "providers": {
            "p": {"api": "lists", "base_url": "http://h.test/v1", "api_key_env": "K"},
            "other": {"api": "none", "base_url": "http://h.test/v1", "api_key_env": "K"},
            "locked": {"api": "lists", "base_url": "http://h.test/v1", "api_key_env": "UNSET"}}}"#,
    )
    .expect("write the config");
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("SERVO_HOME", &dir.path().display().to_string())
        .with_env("K", "a-long-enough-key");
    let config = load(&sources, None).expect("loads");
    let lists = Arc::new(Lists(std::sync::atomic::AtomicUsize::new(0)));
    let providers = ConfiguredProviders::new(config, sources.env, None)
        .with_factories([Arc::clone(&lists) as Arc<dyn ProviderFactory>]);

    assert_eq!(providers.listed_models("p"), None);
    assert_eq!(
        lists.0.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "looking at the list asks for nothing"
    );
    let listed = providers.list_models("p").await.expect("lists");
    assert_eq!(listed.models(), Some(&[ListedModel::new("one")][..]));
    assert_eq!(providers.listed_models("p").as_deref(), Some(&listed));

    let error = providers.list_models("p").await.expect_err("refused");
    assert!(!error.to_string().contains("a-long-enough-key"), "{error}");
    assert_eq!(
        providers.listed_models("p").as_deref(),
        Some(&listed),
        "a failure leaves the list from before"
    );
    let none = providers.list_models("p").await.expect("answers");
    assert_eq!(none.models(), None);
    assert_eq!(providers.listed_models("p").as_deref(), Some(&none));

    for (provider, says) in [
        ("other", "no enabled plugin implements"),
        ("locked", "UNSET"),
        ("missing", "is not defined"),
    ] {
        let error = providers.list_models(provider).await.expect_err("fails");
        assert!(error.to_string().contains(says), "{error}");
    }
}

#[test]
fn what_the_endpoint_lists_reaches_the_model_and_the_checks_of_its_config() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        r#"{"model": {"default": "p/one"}, "providers": {
            "p": {"base_url": "http://h.test/v1", "api_key_env": "K"},
            "q": {"base_url": "http://q.test/v1", "api_key_env": "K", "models": {
                "strict": {"request": {"response_format": "json_object"}}}}}}"#,
    )
    .expect("write the config");
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("SERVO_HOME", &dir.path().display().to_string())
        .with_env("K", "k");
    let config = load(&sources, None).expect("loads");
    let list = |config: &crate::config::Config, provider: &str, model: ListedModel| {
        let endpoint = config
            .provider_endpoint(provider, &sources.env)
            .expect("is configured");
        let listing =
            crate::config::ModelListing::new(Some(vec![model]), std::time::SystemTime::now());
        config.listings.save(&endpoint, &listing).expect("saves");
    };
    list(
        &config,
        "p",
        ListedModel::new("one")
            .with_context_window(Some(64_000))
            .with_efforts(Some(vec!["deep".parse().expect("a level")])),
    );

    let providers = ConfiguredProviders::new(config.clone(), sources.env.clone(), None)
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    let (_, _, profile) = providers.resolve("p/one").expect("resolves");
    assert_eq!(profile, config.reasoning_profile(&config.model));
    assert_eq!(profile.context_window, Some(64_000));
    let refused = profile.refusal("p", "one", &"high".parse().expect("a level"));
    assert!(
        refused.contains("supported: deep (from the provider's model list)"),
        "{refused}"
    );

    // An address from the environment is another endpoint, which has listed nothing.
    let mut moved = sources.env.clone();
    moved.insert(
        "SERVO_BASE_URL".to_owned(),
        "http://moved.test/v1".to_owned(),
    );
    let providers = ConfiguredProviders::new(config.clone(), moved, None)
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
    let (_, _, profile) = providers.resolve("p/one").expect("resolves");
    assert_eq!(profile.context_window, None);

    list(
        &config,
        "q",
        ListedModel::new("strict").with_structured_output(Some(false)),
    );
    let refused = load(&sources, None).expect_err("refused").to_string();
    assert!(
        refused
            .contains("q/strict is listed without structured output in the provider's model list"),
        "{refused}"
    );
    let diagnosed = crate::config::diagnose(&mut sources.clone());
    assert!(
        diagnosed
            .errors
            .iter()
            .any(|error| error.to_string() == refused),
        "the diagnosis refuses what a load does"
    );
}

/// A config whose one provider is `entry`, called `p`, on `model`.
fn on_a_preset(entry: &str, model: &str) -> ConfiguredProviders {
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.json");
    let text = format!(r#"{{"model": {{"default": "p/{model}"}}, "providers": {{"p": {entry}}}}}"#);
    std::fs::write(&path, text).expect("write the config");
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("K", "k");
    let config = load(&sources, None).expect("loads");
    ConfiguredProviders::new(config, sources.env, None).with_factories([
        Arc::new(super::ChatCompletionsFactory) as Arc<dyn ProviderFactory>,
        Arc::new(super::ResponsesFactory),
    ])
}

#[test]
fn a_setting_the_preferred_api_lacks_names_the_api_that_takes_it() {
    let url = r#""base_url": "https://api.openai.com/v1", "api_key_env": "K""#;
    let seeded = r#""models": {"gpt-6.2-sol": {"request": {"seed": 7}}}"#;
    for setting in [r#""extra_body": {"seed": 7}"#, seeded] {
        let refused = |entry: String| {
            on_a_preset(&entry, "gpt-6.2-sol")
                .lazy_primary()
                .err()
                .map(|error| error.to_string())
        };
        let error = refused(format!("{{{url}, {setting}}}")).expect("responses has no seed");
        assert!(error.contains("seed"), "{error}");
        assert!(
            error.contains(r#"set providers.p.api to "chat_completions""#),
            "{error}"
        );
        let stated = refused(format!(r#"{{{url}, "api": "responses", {setting}}}"#));
        assert!(!stated.expect("still refused").contains("chat_completions"));
        let back = refused(format!(
            r#"{{{url}, "api": "chat_completions", {setting}}}"#
        ));
        assert_eq!(back, None);
    }
}

#[test]
fn a_server_that_needs_no_key_is_sent_none() {
    let providers = on_a_preset(r#"{"preset": "ollama"}"#, "qwen3.8:32b");
    let key = super::resolve_key(&providers.config.endpoint, &BTreeMap::new(), None);
    assert_eq!(key.expect("nothing to read").expose_secret(), "");
    assert!(super::bearer("").expect("no header").is_empty());
    let sent = super::bearer("sk-1").expect("a header");
    assert_eq!(sent["authorization"], "Bearer sk-1");
    let error = super::bearer("sk\n1").expect_err("not a header value");
    assert!(!error.to_string().contains("sk"), "{error}");
}

/// What [`bounded_reply`] lets through of `deltas`: how many, and the refusal.
async fn bounded(deltas: Vec<ModelDelta>) -> (usize, Option<String>) {
    let stream = Box::pin(futures::stream::iter(deltas.into_iter().map(Ok)));
    let mut stream = bounded_reply(stream);
    let mut passed = 0;
    while let Some(item) = stream.next().await {
        match item {
            Ok(_) => passed += 1,
            Err(error) => return (passed, Some(error.to_string())),
        }
    }
    (passed, None)
}

#[tokio::test]
async fn a_reply_that_holds_too_much_ends_in_an_error() {
    let half = ModelDelta::Text(TextDelta::new("x".repeat(MAX_REPLY_BYTES / 2)));
    let fits = vec![half.clone(), half.clone()];
    assert_eq!(bounded(fits).await, (2, None));

    let (passed, refused) = bounded(vec![half.clone(), half.clone(), half]).await;

    assert_eq!(passed, 2);
    assert!(refused.expect("refused").contains("bytes"));
}

#[tokio::test]
async fn a_reply_with_too_many_tool_calls_ends_in_an_error() {
    // One place each, and then one place with an id each.
    for by_place in [true, false] {
        let call = |nth: usize| ModelDelta::ToolCall {
            index: if by_place {
                u32::try_from(nth).expect("small")
            } else {
                0
            },
            id: Some(CallId::new(format!("call-{nth}"))),
            name: Some("bash".to_owned()),
            arguments: None,
            opaque: None,
        };
        let fits = (0..MAX_REPLY_TOOL_CALLS).map(call).collect();
        assert_eq!(bounded(fits).await, (MAX_REPLY_TOOL_CALLS, None));

        let over = (0..=MAX_REPLY_TOOL_CALLS).map(call).collect();
        let (passed, refused) = bounded(over).await;

        assert_eq!(passed, MAX_REPLY_TOOL_CALLS);
        assert!(refused.expect("refused").contains("tool calls"));
    }
}

#[test]
fn only_an_address_of_this_machine_is_loopback() {
    for here in [
        "http://localhost:1234/v1",
        "http://LOCALHOST./v1",
        "http://127.0.0.1/v1",
        "http://127.1.2.3:80",
        "http://[::1]:8080/v1",
    ] {
        assert!(is_loopback_url(here), "{here}");
    }
    for away in [
        "http://127.0.0.1:80@example.test/v1",
        "http://localhost.example.test/v1",
        "http://127.0.0.1.example.test",
        "https://api.example.test/v1",
        "not a url",
    ] {
        assert!(!is_loopback_url(away), "{away}");
    }
}

#[tokio::test]
async fn a_configured_provider_is_read_through_the_reply_limit() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("has an address");
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        let mut asked = [0_u8; 4_096];
        let _ = socket.read(&mut asked).await;
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n";
        let _ = socket.write_all(head.as_bytes()).await;
        let event = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{}\"}}}}]}}\n\n",
            "x".repeat(512 << 10)
        );
        for _ in 0..=MAX_REPLY_BYTES / (512 << 10) {
            if socket.write_all(event.as_bytes()).await.is_err() {
                return;
            }
        }
        let _ = socket.write_all(b"data: [DONE]\n\n").await;
    });
    let dir = tempfile::tempdir().expect("a temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"model": {{"default": "local/qwen"}}, "providers": {{"local": {{"base_url": "http://{address}", "api_key_env": "K"}}}}}}"#
        ),
    )
    .expect("write the config");
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("K", "k");
    let config = load(&sources, None).expect("loads");
    let provider = ConfiguredProviders::new(config, sources.env, None)
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>])
        .lazy_primary()
        .expect("builds");
    provider.prepare().await.expect("prepares");
    let request = servo_agent_plugin_sdk::ModelRequest::new(
        String::new(),
        vec![servo_agent_plugin_sdk::Message::user("hello".to_owned())],
        Vec::new(),
        serde_json::Map::new(),
        None,
        false,
        servo_agent_plugin_sdk::Media::default(),
    );
    let wire = provider.encode(&request).expect("encodes");

    let mut reply = provider
        .send(wire, servo_agent_plugin_sdk::CancellationToken::new())
        .await
        .expect("sends");

    let mut last = None;
    while let Some(item) = reply.next().await {
        last = Some(item);
    }
    let error = last.expect("an outcome").expect_err("refused").to_string();
    assert!(error.contains("the reply holds more than"), "{error}");
}

/// Reflection asks it, on the owner's account.
#[test]
fn the_owners_own_model_is_the_one_they_name_or_one_beside_the_session() {
    use servo_agent_plugin_sdk::{ModelRef, OwnChoice};

    let dir = tempfile::tempdir().expect("tempdir");
    let user = dir.path().join("user.json");
    let written = serde_json::json!({"providers": {
        "main": {"preset": "anthropic", "api_key_env": "K",
            "pricing": {"input_per_mtok": 1.0, "output_per_mtok": 5.0}},
        "judge": {"base_url": "https://judge.test", "api_key_env": "K", "api": "systemone"},
    }});
    std::fs::write(&user, written.to_string()).expect("write");
    let sources = Sources::new(dir.path())
        .with_user_config(user)
        .with_env("K", "k");
    let config = load(&sources, Some("main/claude-opus-5-6")).expect("loads");
    let host = ConfiguredProviders::new(config, sources.env, None)
        .with_factories([Arc::new(crate::MessagesFactory) as Arc<dyn ProviderFactory>]);
    let named = |spec: &str| host.own_model(&OwnChoice::Named(spec.to_owned()));
    let refused = |spec: &str| named(spec).err().expect("a refusal").to_string();

    let beside = OwnChoice::Beside(ModelRef::new("main", "claude-opus-5-6"));
    let beside = host.own_model(&beside).expect("a small model");
    assert_eq!(beside.served.1.model, "claude-haiku-5-5");
    assert!(beside.price.is_some());
    let own = named("main/claude-opus-5-6").expect("the named one");
    assert_eq!(own.served.1.provider, "main");
    assert_eq!(own.served.1.model, "claude-opus-5-6");
    assert!(refused("judge/jev").contains("cannot write"));
    assert!(refused("nobody/small").contains("nobody"));
}

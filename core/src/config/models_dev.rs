//! What Servo reads from the models.dev catalog, as a fallback behind config: a
//! model's context window, and a few per-model facts (the field its reasoning
//! arrives in, tool calling, structured output, audio input) that fill a
//! capability the config leaves undeclared (ADR-0028).
//!
//! Pricing and cache rates are not read here. The catalog is fetched at most once
//! a day into a small cache file, and a session reads the cache, never the
//! network, so a lookup cannot slow or fail a turn. A model or field the cache
//! does not know is unknown, and unknown means the config's default applies.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_sdk::ReasoningEcho;

/// Where the catalog is fetched from unless `SERVO_MODELS_DEV_URL` says otherwise.
pub const DEFAULT_URL: &str = "https://models.dev/api.json";

/// The environment variable that names another catalog URL; empty turns the fetch
/// off, which is what a test or an offline machine wants.
pub const URL_VARIABLE: &str = "SERVO_MODELS_DEV_URL";

/// How old the cache may be before a session asks for a fresh one.
pub const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// How long one fetch may take, connection and body together.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest catalog body read. The real one is a little over a megabyte.
const MAX_BODY: usize = 16 * 1024 * 1024;

/// The cache's file name under the servo home.
const CACHE_FILE: &str = "models-dev.json";

/// What the catalog says about one model beyond its window. A field the catalog
/// does not state, or that the consulted listings disagree about, is `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFacts {
    /// The field the model's reasoning arrives and is echoed in: only
    /// `reasoning_content` and `reasoning_details` are published, so only those
    /// two ever appear here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_field: Option<ReasoningEcho>,
    /// Whether the model supports tool calling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<bool>,
    /// Whether the model supports structured output. Loosely defined upstream,
    /// so it is trusted only to refuse, never to enable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<bool>,
    /// Whether audio is among the model's input modalities: true when listed,
    /// false when other inputs are listed without it, unknown when none are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_input: Option<bool>,
}

impl ModelFacts {
    /// Read the facts out of one catalog model object.
    fn from_model(model: &Value) -> Self {
        let reasoning_field = match model
            .get("interleaved")
            .and_then(|interleaved| interleaved.get("field"))
            .and_then(Value::as_str)
        {
            Some("reasoning_content") => Some(ReasoningEcho::ReasoningContent),
            Some("reasoning_details") => Some(ReasoningEcho::ReasoningDetails),
            _ => None,
        };
        let audio_input = model
            .get("modalities")
            .and_then(|modalities| modalities.get("input"))
            .and_then(Value::as_array)
            .map(|inputs| inputs.iter().any(|input| input.as_str() == Some("audio")));
        Self {
            reasoning_field,
            tool_call: model.get("tool_call").and_then(Value::as_bool),
            structured_output: model.get("structured_output").and_then(Value::as_bool),
            audio_input,
        }
    }

    /// The facts every one of `listings` agrees on, field by field.
    fn agreed(listings: &[&Self]) -> Self {
        fn same<T: Copy + PartialEq>(
            listings: &[&ModelFacts],
            field: impl Fn(&ModelFacts) -> Option<T>,
        ) -> Option<T> {
            let first = field(listings.first()?);
            listings
                .iter()
                .all(|facts| field(facts) == first)
                .then_some(first)
                .flatten()
        }
        Self {
            reasoning_field: same(listings, |facts| facts.reasoning_field),
            tool_call: same(listings, |facts| facts.tool_call),
            structured_output: same(listings, |facts| facts.structured_output),
            audio_input: same(listings, |facts| facts.audio_input),
        }
    }
}

/// What the cache knows: each provider's models, their context windows, and the
/// per-model facts.
///
/// The name predates the facts; the type is still the one cache the catalog fills.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextWindows {
    fetched_at: u64,
    /// When a refresh was last tried, which a failed one still records.
    attempted_at: u64,
    windows: BTreeMap<String, BTreeMap<String, u64>>,
    /// Every listed model, windowed or not, so a listing that says nothing about a
    /// field still counts when listings are compared.
    facts: BTreeMap<String, BTreeMap<String, ModelFacts>>,
    /// Whether the cache file carried a `facts` key at all. One written before the
    /// facts existed did not, and is stale until a refresh writes them.
    has_facts: bool,
}

impl ContextWindows {
    /// The cache file under `home`.
    #[must_use]
    pub fn cache_path(home: &Path) -> PathBuf {
        home.join("cache").join(CACHE_FILE)
    }

    /// Read the models.dev `api.json` shape: providers by id, each with `models` by
    /// id, each model with `limit.context`. A model without a positive window is
    /// left out.
    ///
    /// # Errors
    ///
    /// A message when `text` is not a JSON object of providers.
    pub fn from_catalog(text: &str, fetched_at: u64) -> Result<Self, String> {
        let catalog: Value =
            serde_json::from_str(text).map_err(|error| format!("not JSON: {error}"))?;
        let providers = catalog
            .as_object()
            .ok_or_else(|| "not an object of providers".to_owned())?;
        let mut windows = BTreeMap::new();
        let mut facts = BTreeMap::new();
        for (provider, entry) in providers {
            let Some(models) = entry.get("models").and_then(Value::as_object) else {
                continue;
            };
            let listed: BTreeMap<String, ModelFacts> = models
                .iter()
                .filter(|(_, model)| model.is_object())
                .map(|(id, model)| (id.clone(), ModelFacts::from_model(model)))
                .collect();
            if !listed.is_empty() {
                facts.insert(provider.clone(), listed);
            }
            let known: BTreeMap<String, u64> = models
                .iter()
                .filter_map(|(id, model)| {
                    let window = model.get("limit")?.get("context")?.as_u64()?;
                    (window > 0).then(|| (id.clone(), window))
                })
                .collect();
            if !known.is_empty() {
                windows.insert(provider.clone(), known);
            }
        }
        Ok(Self {
            fetched_at,
            attempted_at: fetched_at,
            windows,
            facts,
            has_facts: true,
        })
    }

    /// The cache at `path`; absent or unreadable is an empty cache, never an error.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(Value::Object(cache)) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        let fetched_at = cache.get("fetched_at").and_then(Value::as_u64).unwrap_or(0);
        let attempted_at = cache
            .get("attempted_at")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let windows = cache
            .get("windows")
            .and_then(|windows| serde_json::from_value(windows.clone()).ok())
            .unwrap_or_default();
        let facts: Option<BTreeMap<_, _>> = cache
            .get("facts")
            .and_then(|facts| serde_json::from_value(facts.clone()).ok());
        Self {
            fetched_at,
            attempted_at,
            windows,
            has_facts: facts.is_some(),
            facts: facts.unwrap_or_default(),
        }
    }

    /// Write the cache to `path`, replacing any earlier one in one rename.
    ///
    /// # Errors
    ///
    /// The I/O error that stopped it; the old cache is then left as it was.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut cache = Map::new();
        cache.insert("fetched_at".to_owned(), Value::from(self.fetched_at));
        cache.insert("attempted_at".to_owned(), Value::from(self.attempted_at));
        cache.insert(
            "windows".to_owned(),
            serde_json::to_value(&self.windows).unwrap_or_default(),
        );
        // Written only when it was read or fetched: saving an old cache to record an
        // attempt must not make it look like one that already has the facts.
        if self.has_facts {
            cache.insert(
                "facts".to_owned(),
                serde_json::to_value(&self.facts).unwrap_or_default(),
            );
        }
        // Every save writes a file of its own, so sessions saving at once cannot
        // rename each other's half-written or already-renamed temp file.
        static SAVES: AtomicU64 = AtomicU64::new(0);
        let temporary = path.with_extension(format!(
            "json.{}.{}.tmp",
            std::process::id(),
            SAVES.fetch_add(1, Ordering::Relaxed)
        ));
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .and_then(|mut file| file.write_all(Value::Object(cache).to_string().as_bytes()))
            .and_then(|()| std::fs::rename(&temporary, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        written
    }

    /// The window of `model` served by the provider named `provider`.
    ///
    /// The provider name is the config's own, so it matches the catalog's id only
    /// when the person named it the same. When it does not, a model id the catalog
    /// lists under providers that all agree on its window still answers; one they
    /// disagree about does not, because a wrong window is worse than none.
    #[must_use]
    pub fn lookup(&self, provider: &str, model: &str) -> Option<u64> {
        if let Some(window) = self
            .windows
            .get(provider)
            .and_then(|models| models.get(model))
        {
            return Some(*window);
        }
        let mut seen = self.windows.values().filter_map(|models| models.get(model));
        let first = *seen.next()?;
        seen.all(|window| *window == first).then_some(first)
    }

    /// What the catalog says about `model` served by the provider named `provider`.
    ///
    /// The same rule as [`lookup`](Self::lookup), field by field: the provider's own
    /// listing answers when it has the model; otherwise every provider that lists
    /// the model is consulted, and a field they do not all agree on is unknown,
    /// because a wrong fact is worse than none.
    #[must_use]
    pub fn facts(&self, provider: &str, model: &str) -> ModelFacts {
        if let Some(own) = self
            .facts
            .get(provider)
            .and_then(|models| models.get(model))
        {
            return *own;
        }
        let listings: Vec<&ModelFacts> = self
            .facts
            .values()
            .filter_map(|models| models.get(model))
            .collect();
        ModelFacts::agreed(&listings)
    }

    /// Whether a session should try to fetch a fresh catalog now: the cache is
    /// [stale](Self::is_stale) and no attempt, successful or not, was made within
    /// `max_age`. A catalog that cannot be reached is therefore tried once a day and
    /// not by every session.
    #[must_use]
    pub fn refresh_due(&self, now: SystemTime, max_age: Duration) -> bool {
        let now = now
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let tried_recently =
            self.attempted_at <= now && now - self.attempted_at <= max_age.as_secs();
        self.is_stale(UNIX_EPOCH + Duration::from_secs(now), max_age) && !tried_recently
    }

    /// Whether a session should ask for a fresh catalog: there is none, or it
    /// predates the facts, or it is older than `max_age`, or it claims to come from
    /// the future.
    #[must_use]
    pub fn is_stale(&self, now: SystemTime, max_age: Duration) -> bool {
        let now = now
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.windows.is_empty()
            || !self.has_facts
            || self.fetched_at > now
            || now - self.fetched_at > max_age.as_secs()
    }
}

/// Fetch the catalog from `url` and replace the cache at `path` with its windows.
///
/// Bounded in time and size, and all-or-nothing for the catalog: any failure keeps
/// the last good windows, so offline use keeps the last good answer. The attempt
/// itself is recorded first, so a failure is not retried until a day has passed.
///
/// # Errors
///
/// A one-line reason: unreachable, a status other than success, too large, or not
/// a catalog.
pub async fn refresh(url: &str, path: &Path, now: SystemTime) -> Result<(), String> {
    refresh_bounded(url, path, now, MAX_BODY).await
}

async fn refresh_bounded(
    url: &str,
    path: &Path,
    now: SystemTime,
    max_body: usize,
) -> Result<(), String> {
    let now_secs = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    // The attempt is recorded before the fetch, so a catalog that is down, slow, or
    // killed mid-fetch is tried once a day and not by every session that starts.
    let mut held = ContextWindows::load(path);
    held.attempted_at = now_secs;
    let _ = held.save(path);

    let client = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("could not reach the catalog: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("the catalog answered {}", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > max_body as u64)
    {
        return Err("the catalog is larger than the limit".to_owned());
    }
    // Read as it arrives, so a body with no length that never ends is cut off at
    // the limit and not held in memory until the timeout.
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("the catalog could not be read: {error}"))?
    {
        if body.len() + chunk.len() > max_body {
            return Err("the catalog is larger than the limit".to_owned());
        }
        body.extend_from_slice(&chunk);
    }
    let text = std::str::from_utf8(&body).map_err(|_| "the catalog is not text".to_owned())?;
    let catalog = ContextWindows::from_catalog(text, now_secs)?;
    if catalog.windows.is_empty() {
        return Err("the catalog lists no context windows".to_owned());
    }
    catalog
        .save(path)
        .map_err(|error| format!("the cache could not be written: {error}"))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    const CATALOG: &str = r#"{
        "openai": {"id": "openai", "models": {
            "gpt-5": {"id": "gpt-5", "limit": {"context": 400000, "output": 128000}},
            "no-limit": {"id": "no-limit"},
            "zero": {"limit": {"context": 0}}
        }},
        "azure": {"models": {"gpt-5": {"limit": {"context": 400000}}, "gpt-4o": {"limit": {"context": 128000}}}},
        "github": {"models": {"gpt-4o": {"limit": {"context": 64000}}}},
        "broken": "not a provider"
    }"#;

    fn windows() -> ContextWindows {
        ContextWindows::from_catalog(CATALOG, 1_000).expect("a catalog")
    }

    #[test]
    fn a_model_is_found_under_the_provider_the_config_names() {
        assert_eq!(windows().lookup("openai", "gpt-5"), Some(400_000));
        assert_eq!(windows().lookup("github", "gpt-4o"), Some(64_000));
    }

    #[test]
    fn a_model_under_another_provider_name_answers_only_when_every_listing_agrees() {
        let windows = windows();
        assert_eq!(
            windows.lookup("work-gateway", "gpt-5"),
            Some(400_000),
            "openai and azure list the same window"
        );
        assert_eq!(
            windows.lookup("work-gateway", "gpt-4o"),
            None,
            "azure and github disagree, so nothing is guessed"
        );
    }

    #[test]
    fn a_model_without_a_positive_window_or_not_listed_is_unknown() {
        let windows = windows();
        assert_eq!(windows.lookup("openai", "no-limit"), None);
        assert_eq!(windows.lookup("openai", "zero"), None);
        assert_eq!(windows.lookup("openai", "not-a-model"), None);
        assert_eq!(ContextWindows::default().lookup("openai", "gpt-5"), None);
    }

    #[test]
    fn a_body_that_is_not_a_catalog_is_refused() {
        assert!(ContextWindows::from_catalog("not json", 1).is_err());
        assert!(ContextWindows::from_catalog("[1, 2]", 1).is_err());
    }

    #[test]
    fn the_cache_round_trips_and_a_missing_or_corrupt_one_is_empty() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());

        assert_eq!(ContextWindows::load(&path), ContextWindows::default());

        windows().save(&path).expect("saved");
        assert_eq!(ContextWindows::load(&path), windows());

        std::fs::write(&path, "{ not json").expect("corrupted");
        assert_eq!(
            ContextWindows::load(&path),
            ContextWindows::default(),
            "an unreadable cache is no cache"
        );
    }

    #[test]
    fn the_cache_is_stale_when_empty_old_or_from_the_future() {
        let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
        let fresh = ContextWindows::from_catalog(CATALOG, 10_000_000 - 60).unwrap();
        assert!(!fresh.is_stale(now, MAX_AGE));

        let old = ContextWindows::from_catalog(CATALOG, 10_000_000 - 90_000).unwrap();
        assert!(old.is_stale(now, MAX_AGE));

        let future = ContextWindows::from_catalog(CATALOG, 10_000_000 + 60).unwrap();
        assert!(future.is_stale(now, MAX_AGE), "a clock that moved back");

        assert!(ContextWindows::default().is_stale(now, MAX_AGE));
    }

    /// A catalog excerpt in the shape models.dev publishes, covering each way a model
    /// can describe its reasoning field, tool calling, structured output, and inputs.
    const FACTS_CATALOG: &str = r#"{
        "deepseek": {"models": {
            "r1": {"limit": {"context": 64000}, "tool_call": true, "structured_output": false,
                   "interleaved": {"field": "reasoning_content"},
                   "modalities": {"input": ["text"], "output": ["text"]}},
            "voice": {"tool_call": false,
                      "modalities": {"input": ["text", "audio"], "output": ["text"]}},
            "blank": {"limit": {"context": 1000}}
        }},
        "openrouter": {"models": {
            "r1": {"limit": {"context": 64000}, "tool_call": true, "structured_output": false,
                   "interleaved": {"field": "reasoning_content"},
                   "modalities": {"input": ["text"], "output": ["text"]}},
            "claude": {"interleaved": {"field": "reasoning_details"}, "tool_call": true,
                       "structured_output": true},
            "plain-interleaved": {"interleaved": true},
            "odd-field": {"interleaved": {"field": "thinking"}},
            "no-input": {"modalities": {"output": ["text"]}},
            "split": {"tool_call": true, "interleaved": {"field": "reasoning_content"}}
        }},
        "azure": {"models": {
            "split": {"tool_call": false, "interleaved": {"field": "reasoning_content"}}
        }},
        "broken": "not a provider"
    }"#;

    fn facts_cache() -> ContextWindows {
        ContextWindows::from_catalog(FACTS_CATALOG, 1_000).expect("a catalog")
    }

    #[test]
    fn a_models_facts_are_read_from_the_catalog_under_the_providers_own_name() {
        let cache = facts_cache();

        let r1 = cache.facts("deepseek", "r1");
        assert_eq!(r1.reasoning_field, Some(ReasoningEcho::ReasoningContent));
        assert_eq!(r1.tool_call, Some(true));
        assert_eq!(r1.structured_output, Some(false));
        assert_eq!(r1.audio_input, Some(false), "inputs listed without audio");

        let claude = cache.facts("openrouter", "claude");
        assert_eq!(
            claude.reasoning_field,
            Some(ReasoningEcho::ReasoningDetails)
        );
        assert_eq!(claude.structured_output, Some(true));
        assert_eq!(claude.audio_input, None, "no modalities, nothing is said");

        let voice = cache.facts("deepseek", "voice");
        assert_eq!(voice.audio_input, Some(true));
        assert_eq!(voice.tool_call, Some(false));
    }

    #[test]
    fn a_reasoning_field_other_than_the_two_the_catalog_names_is_unknown() {
        let cache = facts_cache();
        for model in ["plain-interleaved", "odd-field"] {
            assert_eq!(
                cache.facts("openrouter", model).reasoning_field,
                None,
                "{model}"
            );
        }
        assert_eq!(
            cache.facts("openrouter", "no-input").audio_input,
            None,
            "modalities without an input list say nothing about audio"
        );
        assert_eq!(cache.facts("deepseek", "blank"), ModelFacts::default());
    }

    #[test]
    fn a_provider_name_the_catalog_does_not_use_answers_when_every_listing_agrees() {
        let cache = facts_cache();
        let gateway = cache.facts("work-gateway", "r1");
        assert_eq!(
            gateway.reasoning_field,
            Some(ReasoningEcho::ReasoningContent),
            "deepseek and openrouter list the same field"
        );
        assert_eq!(gateway.structured_output, Some(false));
        assert_eq!(
            cache.facts("work-gateway", "claude").reasoning_field,
            Some(ReasoningEcho::ReasoningDetails),
            "a single listing is an agreement"
        );
    }

    #[test]
    fn listings_that_disagree_on_a_field_leave_that_field_unknown_and_only_that_field() {
        let split = facts_cache().facts("work-gateway", "split");
        assert_eq!(split.tool_call, None, "openrouter and azure disagree");
        assert_eq!(
            split.reasoning_field,
            Some(ReasoningEcho::ReasoningContent),
            "they agree on the reasoning field"
        );
        assert_eq!(
            facts_cache().facts("work-gateway", "not-listed"),
            ModelFacts::default()
        );
        assert_eq!(
            ContextWindows::default().facts("openai", "gpt-5"),
            ModelFacts::default()
        );
    }

    #[test]
    fn the_providers_own_listing_wins_over_other_providers_that_disagree() {
        let cache = facts_cache();
        assert_eq!(cache.facts("azure", "split").tool_call, Some(false));
        assert_eq!(cache.facts("openrouter", "split").tool_call, Some(true));
    }

    #[test]
    fn facts_survive_a_save_and_load() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());

        facts_cache().save(&path).expect("saved");

        let loaded = ContextWindows::load(&path);
        assert_eq!(loaded, facts_cache());
        assert_eq!(
            loaded.facts("openrouter", "claude").reasoning_field,
            Some(ReasoningEcho::ReasoningDetails)
        );
        assert_eq!(loaded.lookup("deepseek", "r1"), Some(64_000), "windows too");
    }

    /// A cache written before facts existed: windows, and no `facts` key.
    fn write_old_cache(path: &Path, fetched_at: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = serde_json::json!({
            "fetched_at": fetched_at,
            "attempted_at": 0,
            "windows": {"openai": {"gpt-5": 400_000}}
        });
        std::fs::write(path, old.to_string()).unwrap();
    }

    #[test]
    fn a_cache_from_before_facts_loads_with_its_windows_and_asks_for_one_refresh() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());
        let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
        write_old_cache(&path, 10_000_000 - 60);

        let old = ContextWindows::load(&path);

        assert_eq!(old.lookup("openai", "gpt-5"), Some(400_000));
        assert_eq!(old.facts("openai", "gpt-5"), ModelFacts::default());
        assert!(
            old.is_stale(now, MAX_AGE),
            "a minute old, but without facts"
        );
        assert!(old.refresh_due(now, MAX_AGE), "nobody tried yet today");
    }

    #[test]
    fn recording_an_attempt_does_not_pass_an_old_cache_off_as_having_facts() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());
        let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
        write_old_cache(&path, 10_000_000 - 60);

        let mut held = ContextWindows::load(&path);
        held.attempted_at = 10_000_000;
        held.save(&path).expect("saved");

        let reloaded = ContextWindows::load(&path);
        assert!(reloaded.is_stale(now, MAX_AGE), "still no facts");
        assert!(
            !reloaded.refresh_due(now + Duration::from_secs(60), MAX_AGE),
            "but it was tried, so not again for a day"
        );
    }

    #[tokio::test]
    async fn one_refresh_repopulates_an_old_cache_with_facts() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());
        write_old_cache(&path, 1_000);
        let url = serve("200 OK", FACTS_CATALOG.to_owned()).await;
        let now = UNIX_EPOCH + Duration::from_secs(5_000);

        refresh(&url, &path, now).await.expect("fetched");

        let cached = ContextWindows::load(&path);
        assert_eq!(cached.facts("deepseek", "voice").audio_input, Some(true));
        assert!(!cached.is_stale(now, MAX_AGE));
    }

    /// Serve one HTTP response on a local port, and say what the request line was.
    async fn serve(status: &'static str, body: String) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let url = format!("http://{}/api.json", listener.local_addr().unwrap());
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await;
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        url
    }

    #[tokio::test]
    async fn a_refresh_replaces_the_cache_with_the_catalogs_windows() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());
        let url = serve("200 OK", CATALOG.to_owned()).await;
        let now = UNIX_EPOCH + Duration::from_secs(5_000);

        refresh(&url, &path, now).await.expect("fetched");

        let cached = ContextWindows::load(&path);
        assert_eq!(cached.lookup("openai", "gpt-5"), Some(400_000));
        assert!(!cached.is_stale(now, MAX_AGE));
    }

    #[tokio::test]
    async fn a_failed_refresh_leaves_the_last_good_catalog_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());
        windows().save(&path).expect("an earlier cache");
        let now = UNIX_EPOCH + Duration::from_secs(5_000);

        let refused = refresh(
            &serve("503 Service Unavailable", String::new()).await,
            &path,
            now,
        )
        .await
        .unwrap_err();
        assert!(refused.contains("503"), "{refused}");

        let garbage = refresh(&serve("200 OK", "<html>".to_owned()).await, &path, now)
            .await
            .unwrap_err();
        assert!(garbage.contains("not JSON"), "{garbage}");

        let empty = refresh(&serve("200 OK", "{}".to_owned()).await, &path, now)
            .await
            .unwrap_err();
        assert!(empty.contains("no context windows"), "{empty}");

        let offline = refresh(&closed_port().await, &path, now).await.unwrap_err();
        assert!(offline.contains("could not reach"), "{offline}");

        let kept = ContextWindows::load(&path);
        assert_eq!(
            kept.windows,
            windows().windows,
            "the windows are as they were"
        );
        assert_eq!(kept.fetched_at, 1_000, "and so is when they were fetched");
    }

    /// A port nothing listens on: offline.
    async fn closed_port() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        format!("http://{}/api.json", listener.local_addr().unwrap())
    }

    /// An unreachable catalog is tried once a day, not by every session: the failed
    /// attempt is recorded, with or without an earlier catalog, and only a day later
    /// is a session due to try again.
    #[tokio::test]
    async fn a_failed_attempt_is_recorded_so_the_catalog_is_not_retried_by_every_session() {
        let day = MAX_AGE;
        let start = UNIX_EPOCH + Duration::from_secs(10_000_000);
        for earlier in [true, false] {
            let dir = tempfile::tempdir().expect("temp dir");
            let path = ContextWindows::cache_path(dir.path());
            if earlier {
                ContextWindows::from_catalog(CATALOG, 1_000)
                    .unwrap()
                    .save(&path)
                    .expect("an old cache");
            }
            assert!(
                ContextWindows::load(&path).refresh_due(start, day),
                "due before"
            );

            refresh(&closed_port().await, &path, start)
                .await
                .unwrap_err();

            let after = ContextWindows::load(&path);
            assert!(
                !after.refresh_due(start + Duration::from_secs(60), day),
                "a minute later nobody asks again (earlier cache: {earlier})"
            );
            assert!(
                after.refresh_due(start + day + Duration::from_secs(60), day),
                "a day later it is tried again"
            );
            assert_eq!(after.lookup("openai", "gpt-5").is_some(), earlier);
        }
    }

    /// The body is cut off while it is read: a catalog with no length that never
    /// stops is refused at the limit, not buffered until the timeout.
    #[tokio::test]
    async fn an_endless_unsized_body_is_refused_at_the_limit_while_it_streams() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let url = format!("http://{}/api.json", listener.local_addr().unwrap());
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await;
                let head = "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ncontent-type: application/json\r\n\r\n";
                if stream.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                let chunk = format!("400\r\n{}\r\n", "x".repeat(0x400));
                while stream.write_all(chunk.as_bytes()).await.is_ok() {}
            }
        });
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());

        let outcome = tokio::time::timeout(
            Duration::from_secs(3),
            refresh_bounded(&url, &path, UNIX_EPOCH, 8 * 1024),
        )
        .await
        .expect("the limit stops the read long before the fetch timeout");

        let error = outcome.unwrap_err();
        assert!(error.contains("larger than the limit"), "{error}");
        assert!(ContextWindows::load(&path).windows.is_empty());
    }

    /// Sessions share the cache file, so each save writes a file of its own and
    /// renames it into place: a leftover temp file of another save does not stand in
    /// the way, and none is left behind.
    #[test]
    fn saves_do_not_share_a_temp_file_and_leave_none_behind() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::create_dir(path.with_extension("json.tmp")).expect("a squatter on the old name");

        windows().save(&path).expect("saved");
        assert_eq!(ContextWindows::load(&path), windows());

        let strays: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != "models-dev.json" && name != "models-dev.json.tmp")
            .collect();
        assert!(strays.is_empty(), "{strays:?}");
    }

    #[test]
    fn many_sessions_saving_at_once_all_succeed_and_leave_a_whole_cache() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = std::sync::Arc::new(ContextWindows::cache_path(dir.path()));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let path = std::sync::Arc::clone(&path);
                std::thread::spawn(move || {
                    for _ in 0..25 {
                        windows().save(&path).expect("a concurrent save");
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("no panic");
        }
        assert_eq!(ContextWindows::load(&path), windows());
    }
}

//! What Servo reads from the models.dev catalog, as a fallback behind config: a
//! model's context window, what it costs, and a few facts about it (the field its
//! reasoning arrives in, tool calling, structured output, audio input) that fill a
//! capability the config leaves undeclared (ADR-0041).
//!
//! A price is the input and output rates, the cache read and write rates, and the
//! rates a longer prompt pays instead. The catalog is fetched at most once a day
//! into a cache file, and a session reads the cache, never the network, so a
//! lookup cannot slow or fail a turn. A model or field the cache does not know is
//! unknown: an unknown window stays unknown, an unpriced model has no price, and
//! an unknown fact means the config's default applies.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_sdk::{PriceCatalog, Pricing, Rates, ReasoningEcho, Tier};

/// Where the catalog is fetched from unless `SERVO_MODELS_DEV_URL` says otherwise.
pub const DEFAULT_URL: &str = "https://models.dev/api.json";

/// The environment variable that names another catalog URL; empty turns the fetch
/// off, which is what a test or an offline machine wants.
pub const URL_VARIABLE: &str = "SERVO_MODELS_DEV_URL";

/// How old the cache may be before a session asks for a fresh one.
pub const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// How long one fetch may take, connection and body together.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest catalog body read. The real one is about 7 MB (2026-12), so the cap
/// leaves it a little over twice that to grow into.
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
            .filter(|inputs| !inputs.is_empty())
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

/// What the cache knows: each provider's models, their context windows, what they
/// charge, and the per-model facts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelCatalog {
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
    prices: PriceCatalog,
}

impl ModelCatalog {
    /// The cache file under `home`.
    #[must_use]
    pub fn cache_path(home: &Path) -> PathBuf {
        home.join("cache").join(CACHE_FILE)
    }

    /// Read the models.dev `api.json` shape: providers by id, each with `models` by
    /// id, each model with `limit.context` and `cost`. A model without a positive
    /// window has no window, and one without a `cost` this build can read has no
    /// price; it can have either without the other.
    ///
    /// A cost is read whole or not at all: it needs a finite, non-negative
    /// `input` and `output`, optional `cache_read` and `cache_write`, and every
    /// entry of `tiers` must be a rate set for a `context` size. A model with one
    /// it cannot read is unpriced, because a tier left out would understate what a
    /// request past its size costs. The `reasoning` and audio rates are ignored:
    /// usage does not separate those tokens.
    ///
    /// Every model a provider lists is kept as a listing, priced or not. One with no
    /// usable price stays unpriced for its own provider and, since another
    /// provider's price for the same model id could undercount it, for any other
    /// provider name too.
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
        let mut prices = BTreeMap::new();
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
            let listed: BTreeMap<String, Option<Pricing>> = models
                .iter()
                .map(|(id, model)| {
                    let price = model
                        .get("cost")
                        .and_then(Value::as_object)
                        .and_then(|cost| price_from(cost, catalog_tier_size));
                    (id.clone(), price)
                })
                .collect();
            if !listed.is_empty() {
                prices.insert(provider.clone(), listed);
            }
        }
        Ok(Self {
            fetched_at,
            attempted_at: fetched_at,
            windows,
            facts,
            has_facts: true,
            prices: PriceCatalog::new(prices),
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
        let prices = cache.get("prices").map(saved_prices).unwrap_or_default();
        Self {
            fetched_at,
            attempted_at,
            windows,
            has_facts: facts.is_some(),
            facts: facts.unwrap_or_default(),
            prices,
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
        cache.insert("prices".to_owned(), saved_prices_value(&self.prices));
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
    pub fn context_window(&self, provider: &str, model: &str) -> Option<u64> {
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
    /// The same rule as [`context_window`](Self::context_window), field by field: the provider's own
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

    /// What the catalog says models charge, looked up by the same provider rule as
    /// [`context_window`](Self::context_window), except that a model any provider
    /// lists without a usable price is never priced by agreement.
    #[must_use]
    pub fn price_catalog(&self) -> PriceCatalog {
        self.prices.clone()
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
    /// lacks windows, priced models, or facts (a cache written before prices or
    /// facts were kept has none), or it is older than `max_age`, or it claims to
    /// come from the future.
    #[must_use]
    pub fn is_stale(&self, now: SystemTime, max_age: Duration) -> bool {
        let now = now
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.windows.is_empty()
            || !self.has_facts
            || self.prices.is_empty()
            || self.fetched_at > now
            || now - self.fetched_at > max_age.as_secs()
    }
}

/// A price from an object of `input`, `output`, and optional `cache_read` and
/// `cache_write` rates in USD per million tokens, and an optional `tiers` list of
/// such objects. `tier_size` reads where one tier starts, which the catalog and the
/// cache spell differently.
///
/// Nothing at all when any of it cannot be read: see [`ModelCatalog::from_catalog`].
fn price_from(
    cost: &Map<String, Value>,
    tier_size: fn(&Map<String, Value>) -> Option<u64>,
) -> Option<Pricing> {
    let mut tiers = Vec::new();
    if let Some(listed) = cost.get("tiers") {
        for tier in listed.as_array()? {
            let tier = tier.as_object()?;
            tiers.push(Tier {
                over_input_tokens: tier_size(tier)?,
                rates: rates_from(tier)?,
            });
        }
    }
    Some(Pricing::new(rates_from(cost)?).with_tiers(tiers))
}

/// One set of rates; `None` when the object lacks an input or output rate, or a
/// rate it states is not a number servo can price with.
fn rates_from(object: &Map<String, Value>) -> Option<Rates> {
    // A rate that is stated must be a number: an absent one is `Some(None)`.
    let optional = |key: &str| match object.get(key) {
        None => Some(None),
        Some(rate) => rate.as_f64().map(Some),
    };
    Rates::per_mtok(
        object.get("input")?.as_f64()?,
        object.get("output")?.as_f64()?,
        optional("cache_read")?,
        optional("cache_write")?,
    )
    .ok()
}

/// Where a catalog tier starts: `tier: {type: "context", size}`. A tier on
/// anything but the context size, or with no positive size, is not one servo can
/// apply to a request.
fn catalog_tier_size(tier: &Map<String, Value>) -> Option<u64> {
    let tier = tier.get("tier")?.as_object()?;
    if tier.get("type")?.as_str()? != "context" {
        return None;
    }
    tier.get("size")?.as_u64().filter(|size| *size > 0)
}

/// Where a tier of the cache file starts: `over`.
fn saved_tier_size(tier: &Map<String, Value>) -> Option<u64> {
    tier.get("over")?.as_u64()
}

/// The listings of the cache file's `prices` key; a model whose entry is `null` or
/// cannot be read is a listing with no usable price, and the rest are kept.
fn saved_prices(value: &Value) -> PriceCatalog {
    let providers = value.as_object().into_iter().flatten();
    PriceCatalog::new(
        providers
            .filter_map(|(provider, models)| {
                let listed: BTreeMap<String, Option<Pricing>> = models
                    .as_object()?
                    .iter()
                    .map(|(id, price)| {
                        let price = price
                            .as_object()
                            .and_then(|price| price_from(price, saved_tier_size));
                        (id.clone(), price)
                    })
                    .collect();
                (!listed.is_empty()).then(|| (provider.clone(), listed))
            })
            .collect(),
    )
}

/// The cache file's `prices` key: each model's rates in USD per million tokens,
/// the unit the catalog and the config use, with tiers as `over` and their rates.
/// A listing with no usable price is `null`, so it still answers for its own
/// provider and still vetoes the agreement on its model id.
fn saved_prices_value(prices: &PriceCatalog) -> Value {
    let mut providers: BTreeMap<&str, Map<String, Value>> = BTreeMap::new();
    for (provider, model, listing) in prices.listings() {
        providers
            .entry(provider)
            .or_default()
            .insert(model.to_owned(), listing.map_or(Value::Null, saved_price));
    }
    serde_json::to_value(providers).unwrap_or_default()
}

fn saved_price(price: &Pricing) -> Value {
    let mut saved = saved_rates(&price.rates());
    if !price.tiers().is_empty() {
        let tiers = price.tiers().iter().map(|tier| {
            let mut saved = saved_rates(&tier.rates);
            saved.insert("over".to_owned(), Value::from(tier.over_input_tokens));
            Value::Object(saved)
        });
        saved.insert("tiers".to_owned(), tiers.collect());
    }
    Value::Object(saved)
}

fn saved_rates(rates: &Rates) -> Map<String, Value> {
    let mut saved = Map::new();
    saved.insert("input".to_owned(), Value::from(rates.input_per_mtok()));
    saved.insert("output".to_owned(), Value::from(rates.output_per_mtok()));
    if let Some(read) = rates.cache_read_per_mtok() {
        saved.insert("cache_read".to_owned(), Value::from(read));
    }
    if let Some(write) = rates.cache_write_per_mtok() {
        saved.insert("cache_write".to_owned(), Value::from(write));
    }
    saved
}

/// Fetch the catalog from `url` and replace the cache at `path` with its windows
/// and prices.
///
/// Bounded in time and size, and all-or-nothing for the catalog: any failure keeps
/// the last good windows and prices, so offline use keeps the last good answer.
/// The attempt itself is recorded first, so a failure is not retried until a day
/// has passed.
///
/// # Errors
///
/// A one-line reason: unreachable, a status other than success, too large, or not
/// a catalog (one that lists neither a context window nor a price).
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
    let mut held = ModelCatalog::load(path);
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
    let catalog = ModelCatalog::from_catalog(text, now_secs)?;
    if catalog.windows.is_empty() && catalog.prices.is_empty() {
        return Err("the catalog lists no context windows or prices".to_owned());
    }
    catalog
        .save(path)
        .map_err(|error| format!("the cache could not be written: {error}"))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use serde_json::json;
    use servo_agent_sdk::Pricing;

    use super::*;

    const CATALOG: &str = r#"{
        "openai": {"id": "openai", "models": {
            "gpt-5": {"id": "gpt-5", "limit": {"context": 400000, "output": 128000},
                "cost": {"input": 1.25, "output": 10, "cache_read": 0.125, "cache_write": 1.5}},
            "no-limit": {"id": "no-limit", "cost": {"input": 1, "output": 2}},
            "zero": {"limit": {"context": 0}}
        }},
        "azure": {"models": {
            "gpt-5": {"limit": {"context": 400000},
                "cost": {"input": 1.25, "output": 10, "cache_read": 0.125, "cache_write": 1.5}},
            "gpt-4o": {"limit": {"context": 128000}, "cost": {"input": 2.5, "output": 10}}
        }},
        "github": {"models": {"gpt-4o": {"limit": {"context": 64000}, "cost": {"input": 3, "output": 12}}}},
        "broken": "not a provider"
    }"#;

    fn windows() -> ModelCatalog {
        ModelCatalog::from_catalog(CATALOG, 1_000).expect("a catalog")
    }

    #[test]
    fn a_model_is_found_under_the_provider_the_config_names() {
        assert_eq!(windows().context_window("openai", "gpt-5"), Some(400_000));
        assert_eq!(windows().context_window("github", "gpt-4o"), Some(64_000));
    }

    #[test]
    fn a_model_under_another_provider_name_answers_only_when_every_listing_agrees() {
        let windows = windows();
        assert_eq!(
            windows.context_window("work-gateway", "gpt-5"),
            Some(400_000),
            "openai and azure list the same window"
        );
        assert_eq!(
            windows.context_window("work-gateway", "gpt-4o"),
            None,
            "azure and github disagree, so nothing is guessed"
        );
    }

    #[test]
    fn a_model_without_a_positive_window_or_not_listed_is_unknown() {
        let windows = windows();
        assert_eq!(windows.context_window("openai", "no-limit"), None);
        assert_eq!(windows.context_window("openai", "zero"), None);
        assert_eq!(windows.context_window("openai", "not-a-model"), None);
        assert_eq!(
            ModelCatalog::default().context_window("openai", "gpt-5"),
            None
        );
    }

    #[test]
    fn a_body_that_is_not_a_catalog_is_refused() {
        assert!(ModelCatalog::from_catalog("not json", 1).is_err());
        assert!(ModelCatalog::from_catalog("[1, 2]", 1).is_err());
    }

    #[test]
    fn the_cache_round_trips_and_a_missing_or_corrupt_one_is_empty() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());

        assert_eq!(ModelCatalog::load(&path), ModelCatalog::default());

        windows().save(&path).expect("saved");
        assert_eq!(ModelCatalog::load(&path), windows());

        std::fs::write(&path, "{ not json").expect("corrupted");
        assert_eq!(
            ModelCatalog::load(&path),
            ModelCatalog::default(),
            "an unreadable cache is no cache"
        );
    }

    #[test]
    fn the_cache_is_stale_when_empty_old_or_from_the_future() {
        let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
        let fresh = ModelCatalog::from_catalog(CATALOG, 10_000_000 - 60).unwrap();
        assert!(!fresh.is_stale(now, MAX_AGE));

        let old = ModelCatalog::from_catalog(CATALOG, 10_000_000 - 90_000).unwrap();
        assert!(old.is_stale(now, MAX_AGE));

        let future = ModelCatalog::from_catalog(CATALOG, 10_000_000 + 60).unwrap();
        assert!(future.is_stale(now, MAX_AGE), "a clock that moved back");

        assert!(ModelCatalog::default().is_stale(now, MAX_AGE));

        let windows_only = r#"{"p": {"models": {"m": {"limit": {"context": 1}}}}}"#;
        let prices_only = r#"{"p": {"models": {"m": {"cost": {"input": 1, "output": 2}}}}}"#;
        for (text, lacks) in [(windows_only, "prices"), (prices_only, "windows")] {
            let half = ModelCatalog::from_catalog(text, 10_000_000 - 60).unwrap();
            assert!(half.is_stale(now, MAX_AGE), "fresh, but it has no {lacks}");
        }
    }

    /// A catalog of one provider, `p`, holding the one model `m` with this `cost`.
    fn catalog_with_cost(cost: &str) -> String {
        format!(
            r#"{{"p": {{"models": {{"m": {{"limit": {{"context": 1000}}, "cost": {cost}}}}}}}}}"#
        )
    }

    fn price_of(catalog: &str) -> Option<Pricing> {
        ModelCatalog::from_catalog(catalog, 1)
            .expect("a catalog")
            .price_catalog()
            .get("p", "m")
    }

    #[test]
    fn a_models_base_price_and_cache_rates_are_read_from_its_cost() {
        let prices = windows().price_catalog();

        let gpt5 = prices.get("openai", "gpt-5").expect("priced");
        let rates = gpt5.rates();
        assert_eq!(rates.input_per_mtok(), 1.25);
        assert_eq!(rates.output_per_mtok(), 10.0);
        assert_eq!(rates.cache_read_per_mtok(), Some(0.125));
        assert_eq!(rates.cache_write_per_mtok(), Some(1.5));
        assert!(gpt5.tiers().is_empty(), "no tiers were listed");

        let plain = prices
            .get("openai", "no-limit")
            .expect("priced without a window");
        assert_eq!(plain, Pricing::per_mtok(1.0, 2.0).unwrap());
        assert_eq!(
            plain.rates().cache_read_micros(),
            1_000_000,
            "the input rate"
        );
    }

    #[test]
    fn a_free_model_is_priced_at_zero_not_left_unpriced() {
        let free = price_of(&catalog_with_cost(r#"{"input": 0, "output": 0}"#));
        assert_eq!(free, Some(Pricing::per_mtok(0.0, 0.0).unwrap()));
    }

    #[test]
    fn context_tiers_are_read_ascending_and_fall_back_to_their_own_input_rate() {
        // Listed high to low, with the base's cache rates not repeated in a tier.
        let cost = r#"{"input": 1, "output": 4, "cache_read": 0.1, "cache_write": 1.25, "tiers": [
            {"input": 3, "output": 12, "cache_read": 0.3, "cache_write": 3.75,
             "tier": {"type": "context", "size": 200000}},
            {"input": 2, "output": 8, "tier": {"type": "context", "size": 32000}}
        ]}"#;
        let price = price_of(&catalog_with_cost(cost)).expect("priced");

        let thresholds: Vec<u64> = price
            .tiers()
            .iter()
            .map(|tier| tier.over_input_tokens)
            .collect();
        assert_eq!(thresholds, [32_000, 200_000]);
        assert_eq!(price.rates().cache_read_per_mtok(), Some(0.1));

        let middle = price.rates_for(32_001);
        assert_eq!(middle.input_per_mtok(), 2.0);
        assert_eq!(middle.output_per_mtok(), 8.0);
        assert_eq!(
            middle.cache_read_micros(),
            2_000_000,
            "a tier that lists no cache rate does not inherit the base's"
        );
        let top = price.rates_for(200_001);
        assert_eq!(top.cache_read_per_mtok(), Some(0.3));
        assert_eq!(top.cache_write_per_mtok(), Some(3.75));
        assert_eq!(price.rates_for(32_000), price.rates(), "equal is not over");
    }

    /// A tier left out would understate a spend cap, so a model with one the build
    /// cannot read is unpriced rather than priced without it.
    #[test]
    fn a_tier_that_cannot_be_read_leaves_the_whole_model_unpriced() {
        let good = r#"{"input": 2, "output": 8, "tier": {"type": "context", "size": 32000}}"#;
        assert!(
            price_of(&catalog_with_cost(&format!(
                r#"{{"input": 1, "output": 4, "tiers": [{good}]}}"#
            )))
            .is_some(),
            "the control is priced"
        );
        for bad in [
            r#"{"input": 2, "tier": {"type": "context", "size": 32000}}"#,
            r#"{"input": 2, "output": -1, "tier": {"type": "context", "size": 32000}}"#,
            r#"{"input": 2, "output": 8, "tier": {"type": "context"}}"#,
            r#"{"input": 2, "output": 8, "tier": {"type": "context", "size": "big"}}"#,
            r#"{"input": 2, "output": 8, "tier": {"type": "context", "size": 0}}"#,
            r#"{"input": 2, "output": 8, "tier": {"type": "time", "size": 32000}}"#,
            r#"{"input": 2, "output": 8, "tier": {"size": 32000}}"#,
            r#"{"input": 2, "output": 8}"#,
            r#""not a tier""#,
        ] {
            let cost = format!(r#"{{"input": 1, "output": 4, "tiers": [{good}, {bad}]}}"#);
            assert_eq!(price_of(&catalog_with_cost(&cost)), None, "{bad}");
        }
        let not_a_list = r#"{"input": 1, "output": 4, "tiers": {"a": 1}}"#;
        assert_eq!(
            price_of(&catalog_with_cost(not_a_list)),
            None,
            "tiers is a list"
        );
    }

    #[test]
    fn a_model_without_a_cost_or_without_both_rates_is_unpriced() {
        assert!(price_of(&catalog_with_cost(r#"{"input": 1, "output": 10}"#)).is_some());
        for cost in [
            r#"{"output": 10}"#,
            r#"{"input": 1}"#,
            r#"{}"#,
            r#""free""#,
            r#"[1, 2]"#,
            r#"null"#,
        ] {
            assert_eq!(price_of(&catalog_with_cost(cost)), None, "{cost}");
        }
        let no_cost = r#"{"p": {"models": {"m": {"limit": {"context": 1000}}}}}"#;
        assert_eq!(price_of(no_cost), None);
    }

    #[test]
    fn a_rate_that_cannot_be_a_price_leaves_the_model_unpriced() {
        let control = r#"{"input": 1, "output": 10, "cache_read": 0.1, "cache_write": 0}"#;
        assert!(price_of(&catalog_with_cost(control)).is_some());
        for cost in [
            r#"{"input": -1, "output": 10}"#,
            r#"{"input": 1, "output": -0.5}"#,
            r#"{"input": 1, "output": 10, "cache_read": -0.1}"#,
            r#"{"input": 1, "output": 10, "cache_write": -2}"#,
            r#"{"input": "1.25", "output": 10}"#,
            r#"{"input": "NaN", "output": 10}"#,
            r#"{"input": 1, "output": 10, "cache_read": "cheap"}"#,
            r#"{"input": 1, "output": 10, "cache_read": null}"#,
            r#"{"input": 1.0e30, "output": 10}"#,
        ] {
            assert_eq!(price_of(&catalog_with_cost(cost)), None, "{cost}");
        }
    }

    #[test]
    fn the_legacy_and_unusable_cost_keys_are_ignored() {
        let cost = r#"{"input": 1, "output": 4, "reasoning": 9, "input_audio": 7,
            "output_audio": 8, "context_over_200k": {"input": 5, "output": 6}}"#;
        assert_eq!(
            price_of(&catalog_with_cost(cost)),
            Some(Pricing::per_mtok(1.0, 4.0).unwrap())
        );
    }

    #[test]
    fn a_price_is_found_under_the_provider_the_config_names_or_by_agreement() {
        let prices = windows().price_catalog();
        assert_eq!(
            prices.get("github", "gpt-4o"),
            Some(Pricing::per_mtok(3.0, 12.0).unwrap())
        );
        assert_eq!(
            prices.get("work-gateway", "gpt-5"),
            prices.get("openai", "gpt-5"),
            "openai and azure price it the same"
        );
        assert!(prices.get("work-gateway", "gpt-5").is_some());
        assert_eq!(
            prices.get("work-gateway", "gpt-4o"),
            None,
            "azure and github disagree, so nothing is guessed"
        );
        assert_eq!(prices.get("openai", "zero"), None, "listed but unpriced");
        assert_eq!(
            ModelCatalog::default()
                .price_catalog()
                .get("openai", "gpt-5"),
            None
        );
    }

    /// Providers `a` and `b` both list `m`: `b` with a flat price of 1 and 4, `a` as
    /// the model entry `a_entry`.
    fn catalog_where_a_lists(a_entry: &str) -> PriceCatalog {
        let text = format!(
            r#"{{"a": {{"models": {{"m": {a_entry}}}}},
                "b": {{"models": {{"m": {{"cost": {{"input": 1, "output": 4}}}}}}}}}}"#
        );
        ModelCatalog::from_catalog(&text, 1)
            .expect("a catalog")
            .price_catalog()
    }

    /// `a` lists `m` but cannot price it, so `m` is unpriced for `a` and, since a
    /// price from `b` could undercount what `a` really charges, for any other name.
    fn assert_unusable_listing_vetoes(a_entry: &str) {
        let prices = catalog_where_a_lists(a_entry);
        assert_eq!(prices.get("a", "m"), None, "{a_entry}: a's own listing");
        assert_eq!(
            prices.get("elsewhere", "m"),
            None,
            "{a_entry}: b's price does not stand in for a's"
        );
        assert_eq!(
            prices.get("b", "m"),
            Some(Pricing::per_mtok(1.0, 4.0).unwrap()),
            "{a_entry}: b is still priced"
        );
    }

    #[test]
    fn a_listing_with_a_malformed_tier_is_unpriced_and_not_priced_at_another_providers_rates() {
        assert_unusable_listing_vetoes(
            r#"{"cost": {"input": 1, "output": 4, "tiers": [{"input": 2, "output": 8}]}}"#,
        );
    }

    #[test]
    fn a_listing_with_no_cost_vetoes_agreement() {
        assert_unusable_listing_vetoes(r#"{"limit": {"context": 1000}}"#);
        assert_unusable_listing_vetoes(r#"{"cost": null}"#);
        assert_unusable_listing_vetoes(r#"5"#);
    }

    #[test]
    fn a_listing_with_a_non_context_tier_vetoes_agreement() {
        assert_unusable_listing_vetoes(
            r#"{"cost": {"input": 1, "output": 4, "tiers": [
                {"input": 2, "output": 8, "tier": {"type": "time", "size": 32000}}]}}"#,
        );
    }

    #[test]
    fn a_listing_with_a_rate_that_is_not_a_price_vetoes_agreement() {
        assert_unusable_listing_vetoes(r#"{"cost": {"input": -1, "output": 4}}"#);
        assert_unusable_listing_vetoes(r#"{"cost": {"input": 1, "output": "4"}}"#);
        assert_unusable_listing_vetoes(
            r#"{"cost": {"input": 1, "output": 4, "cache_read": null}}"#,
        );
    }

    #[test]
    fn a_listing_that_prices_fine_still_agrees_with_another_provider_that_does_too() {
        let both_priced = catalog_where_a_lists(r#"{"cost": {"input": 1, "output": 4}}"#);
        assert_eq!(
            both_priced.get("elsewhere", "m"),
            Some(Pricing::per_mtok(1.0, 4.0).unwrap()),
            "no unusable listing, so the agreement stands"
        );
    }

    #[test]
    fn the_cache_round_trips_prices_with_their_cache_rates_and_tiers() {
        let tiered = r#"{"p": {"models": {"m": {"cost": {
            "input": 1.25, "output": 10, "cache_read": 0.125, "cache_write": 1.5,
            "tiers": [
                {"input": 2.5, "output": 15, "cache_read": 0.25,
                 "tier": {"type": "context", "size": 200000}},
                {"input": 5, "output": 20, "tier": {"type": "context", "size": 400000}}
            ]}}}}}"#;
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        let catalog = ModelCatalog::from_catalog(tiered, 1_000).expect("a catalog");
        let before = catalog.price_catalog().get("p", "m").expect("priced");
        assert_eq!(before.tiers().len(), 2);

        catalog.save(&path).expect("saved");
        let loaded = ModelCatalog::load(&path);

        assert_eq!(loaded, catalog);
        assert_eq!(loaded.price_catalog().get("p", "m"), Some(before));

        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            saved["prices"]["p"]["m"],
            json!({
                "input": 1.25, "output": 10.0, "cache_read": 0.125, "cache_write": 1.5,
                "tiers": [
                    {"over": 200000, "input": 2.5, "output": 15.0, "cache_read": 0.25},
                    {"over": 400000, "input": 5.0, "output": 20.0}
                ]
            }),
            "USD per million tokens, the unit the catalog and the config use"
        );
    }

    #[test]
    fn a_cache_entry_that_cannot_be_read_leaves_that_model_unpriced_and_the_rest_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let cache = json!({
            "fetched_at": 1_000, "attempted_at": 1_000,
            "windows": {"p": {"m": 1000}},
            "prices": {"p": {
                "good": {"input": 1.0, "output": 2.0},
                "negative": {"input": -1.0, "output": 2.0},
                "bad_tier": {"input": 1.0, "output": 2.0, "tiers": [{"input": 1.0, "output": 2.0}]},
                "text": "free"
            }, "q": "not a provider"}
        });
        std::fs::write(&path, cache.to_string()).unwrap();

        let loaded = ModelCatalog::load(&path);

        let prices = loaded.price_catalog();
        assert_eq!(
            prices.get("p", "good"),
            Some(Pricing::per_mtok(1.0, 2.0).unwrap())
        );
        for model in ["negative", "bad_tier", "text"] {
            assert_eq!(prices.get("p", model), None, "{model}");
        }
        assert_eq!(
            loaded.context_window("p", "m"),
            Some(1000),
            "windows are separate"
        );

        std::fs::write(
            &path,
            json!({"windows": {"p": {"m": 1000}}, "prices": [1]}).to_string(),
        )
        .unwrap();
        let corrupt = ModelCatalog::load(&path);
        assert!(corrupt.price_catalog().is_empty());
        assert_eq!(corrupt.context_window("p", "m"), Some(1000));
    }

    #[test]
    fn the_cache_round_trips_unusable_listings_and_the_veto_they_cast() {
        let text = r#"{
            "a": {"models": {"m": {"cost": {"input": 1, "output": 4,
                "tiers": [{"input": 2, "output": 8}]}}}},
            "b": {"models": {"m": {"cost": {"input": 1, "output": 4}}}}
        }"#;
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        let catalog = ModelCatalog::from_catalog(text, 1_000).expect("a catalog");

        catalog.save(&path).expect("saved");
        let loaded = ModelCatalog::load(&path);

        assert_eq!(loaded, catalog, "the unusable listing is part of the cache");
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["prices"]["a"]["m"], Value::Null);
        assert_eq!(
            saved["prices"]["b"]["m"],
            json!({"input": 1.0, "output": 4.0})
        );
        let prices = loaded.price_catalog();
        assert_eq!(prices.get("a", "m"), None);
        assert_eq!(prices.get("elsewhere", "m"), None, "the veto survives");
        assert_eq!(
            prices.get("b", "m"),
            Some(Pricing::per_mtok(1.0, 4.0).unwrap())
        );
    }

    #[test]
    fn a_cache_entry_that_cannot_be_read_is_an_unusable_listing_that_vetoes_agreement() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let flat = json!({"input": 1.0, "output": 2.0});
        let cache = json!({
            "fetched_at": 1_000, "attempted_at": 1_000,
            "prices": {
                "p": {
                    "good": flat,
                    "gone": null,
                    "negative": {"input": -1.0, "output": 2.0},
                    "bad_tier": {"input": 1.0, "output": 2.0, "tiers": [{"input": 1.0, "output": 2.0}]},
                    "text": "free"
                },
                "q": {"gone": flat, "negative": flat, "bad_tier": flat, "text": flat}
            }
        });
        std::fs::write(&path, cache.to_string()).unwrap();

        let prices = ModelCatalog::load(&path).price_catalog();

        assert_eq!(
            prices.get("p", "good"),
            Some(Pricing::per_mtok(1.0, 2.0).unwrap())
        );
        for model in ["gone", "negative", "bad_tier", "text"] {
            assert_eq!(prices.get("p", model), None, "{model}: its own listing");
            assert_eq!(
                prices.get("elsewhere", model),
                None,
                "{model}: q's price does not stand in for p's"
            );
            assert!(prices.get("q", model).is_some(), "{model}: q is priced");
        }
    }

    #[test]
    fn a_cache_that_lists_only_unusable_models_is_stale() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            json!({"fetched_at": 10_000_000 - 60, "attempted_at": 1,
                   "windows": {"p": {"m": 1000}}, "facts": {},
                   "prices": {"p": {"m": null}}})
            .to_string(),
        )
        .unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(10_000_000);

        let cache = ModelCatalog::load(&path);

        assert_eq!(cache.context_window("p", "m"), Some(1000));
        assert!(cache.price_catalog().is_empty(), "nothing is priced");
        assert!(cache.is_stale(now, MAX_AGE), "so it asks for a refresh");
        assert_eq!(
            cache.price_catalog().get("p", "m"),
            None,
            "though the listing itself is kept"
        );
    }

    /// A cache written before prices were kept has windows and no `prices`: it
    /// still answers for windows, and counts as stale so the next session refreshes
    /// it once.
    #[test]
    fn an_old_cache_with_no_prices_serves_its_windows_and_is_stale() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            json!({"fetched_at": 10_000_000 - 60, "attempted_at": 1,
                   "windows": {"openai": {"gpt-5": 400_000}}, "facts": {}})
            .to_string(),
        )
        .unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(10_000_000);

        let old = ModelCatalog::load(&path);

        assert_eq!(old.context_window("openai", "gpt-5"), Some(400_000));
        assert!(old.price_catalog().is_empty());
        assert!(old.is_stale(now, MAX_AGE), "fresh, but it has no prices");
        assert!(old.refresh_due(now, MAX_AGE), "and nothing tried recently");
    }

    /// A catalog excerpt in the shape models.dev publishes, covering each way a model
    /// can describe its reasoning field, tool calling, structured output, and inputs.
    const FACTS_CATALOG: &str = r#"{
        "deepseek": {"models": {
            "r1": {"limit": {"context": 64000}, "tool_call": true, "structured_output": false,
                   "interleaved": {"field": "reasoning_content"},
                   "modalities": {"input": ["text"], "output": ["text"]},
                   "cost": {"input": 1, "output": 2}},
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
            "empty-input": {"modalities": {"input": [], "output": ["text"]}},
            "split": {"tool_call": true, "interleaved": {"field": "reasoning_content"}}
        }},
        "azure": {"models": {
            "split": {"tool_call": false, "interleaved": {"field": "reasoning_content"}}
        }},
        "broken": "not a provider"
    }"#;

    fn facts_cache() -> ModelCatalog {
        ModelCatalog::from_catalog(FACTS_CATALOG, 1_000).expect("a catalog")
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
        assert_eq!(
            cache.facts("openrouter", "empty-input").audio_input,
            None,
            "an empty input list lists nothing, so it says nothing about audio"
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
            ModelCatalog::default().facts("openai", "gpt-5"),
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
        let path = ModelCatalog::cache_path(dir.path());

        facts_cache().save(&path).expect("saved");

        let loaded = ModelCatalog::load(&path);
        assert_eq!(loaded, facts_cache());
        assert_eq!(
            loaded.facts("openrouter", "claude").reasoning_field,
            Some(ReasoningEcho::ReasoningDetails)
        );
        assert_eq!(
            loaded.context_window("deepseek", "r1"),
            Some(64_000),
            "windows too"
        );
    }

    /// A cache written before facts existed: windows, prices, and no `facts` key.
    fn write_old_cache(path: &Path, fetched_at: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = serde_json::json!({
            "fetched_at": fetched_at,
            "attempted_at": 0,
            "windows": {"openai": {"gpt-5": 400_000}},
            "prices": {"openai": {"gpt-5": {"input": 1.0, "output": 2.0}}}
        });
        std::fs::write(path, old.to_string()).unwrap();
    }

    #[test]
    fn a_cache_from_before_facts_loads_with_its_windows_and_asks_for_one_refresh() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
        write_old_cache(&path, 10_000_000 - 60);

        let old = ModelCatalog::load(&path);

        assert_eq!(old.context_window("openai", "gpt-5"), Some(400_000));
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
        let path = ModelCatalog::cache_path(dir.path());
        let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
        write_old_cache(&path, 10_000_000 - 60);

        let mut held = ModelCatalog::load(&path);
        held.attempted_at = 10_000_000;
        held.save(&path).expect("saved");

        let reloaded = ModelCatalog::load(&path);
        assert!(reloaded.is_stale(now, MAX_AGE), "still no facts");
        assert!(
            !reloaded.refresh_due(now + Duration::from_secs(60), MAX_AGE),
            "but it was tried, so not again for a day"
        );
    }

    #[tokio::test]
    async fn one_refresh_repopulates_an_old_cache_with_facts() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        write_old_cache(&path, 1_000);
        let url = serve("200 OK", FACTS_CATALOG.to_owned()).await;
        let now = UNIX_EPOCH + Duration::from_secs(5_000);

        refresh(&url, &path, now).await.expect("fetched");

        let cached = ModelCatalog::load(&path);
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
    async fn a_refresh_replaces_the_cache_with_the_catalogs_windows_and_prices() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        let url = serve("200 OK", CATALOG.to_owned()).await;
        let now = UNIX_EPOCH + Duration::from_secs(5_000);

        refresh(&url, &path, now).await.expect("fetched");

        let cached = ModelCatalog::load(&path);
        assert_eq!(cached.context_window("openai", "gpt-5"), Some(400_000));
        assert_eq!(
            cached
                .price_catalog()
                .get("openai", "gpt-5")
                .map(|price| price.input_per_mtok()),
            Some(1.25)
        );
        assert!(!cached.is_stale(now, MAX_AGE));
    }

    /// A catalog is worth keeping for either half: prices with no windows is a
    /// catalog, and only one that lists neither is refused.
    #[tokio::test]
    async fn a_catalog_of_prices_alone_is_accepted_and_one_of_neither_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        let now = UNIX_EPOCH + Duration::from_secs(5_000);

        let neither = r#"{"p": {"models": {"m": {"id": "m"}}}}"#;
        let refused = refresh(&serve("200 OK", neither.to_owned()).await, &path, now)
            .await
            .unwrap_err();
        assert!(
            refused.contains("no context windows or prices"),
            "{refused}"
        );
        assert!(ModelCatalog::load(&path).price_catalog().is_empty());

        let prices = r#"{"p": {"models": {"m": {"cost": {"input": 1, "output": 2}}}}}"#;
        refresh(&serve("200 OK", prices.to_owned()).await, &path, now)
            .await
            .expect("prices alone are a catalog");

        let kept = ModelCatalog::load(&path);
        assert_eq!(kept.context_window("p", "m"), None);
        assert!(kept.price_catalog().get("p", "m").is_some());
    }

    #[tokio::test]
    async fn a_failed_refresh_leaves_the_last_good_catalog_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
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

        let kept = ModelCatalog::load(&path);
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
            let path = ModelCatalog::cache_path(dir.path());
            if earlier {
                ModelCatalog::from_catalog(CATALOG, 1_000)
                    .unwrap()
                    .save(&path)
                    .expect("an old cache");
            }
            assert!(
                ModelCatalog::load(&path).refresh_due(start, day),
                "due before"
            );

            refresh(&closed_port().await, &path, start)
                .await
                .unwrap_err();

            let after = ModelCatalog::load(&path);
            assert!(
                !after.refresh_due(start + Duration::from_secs(60), day),
                "a minute later nobody asks again (earlier cache: {earlier})"
            );
            assert!(
                after.refresh_due(start + day + Duration::from_secs(60), day),
                "a day later it is tried again"
            );
            assert_eq!(after.context_window("openai", "gpt-5").is_some(), earlier);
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
        let path = ModelCatalog::cache_path(dir.path());

        let outcome = tokio::time::timeout(
            Duration::from_secs(3),
            refresh_bounded(&url, &path, UNIX_EPOCH, 8 * 1024),
        )
        .await
        .expect("the limit stops the read long before the fetch timeout");

        let error = outcome.unwrap_err();
        assert!(error.contains("larger than the limit"), "{error}");
        assert!(ModelCatalog::load(&path).windows.is_empty());
    }

    /// Sessions share the cache file, so each save writes a file of its own and
    /// renames it into place: a leftover temp file of another save does not stand in
    /// the way, and none is left behind.
    #[test]
    fn saves_do_not_share_a_temp_file_and_leave_none_behind() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::create_dir(path.with_extension("json.tmp")).expect("a squatter on the old name");

        windows().save(&path).expect("saved");
        assert_eq!(ModelCatalog::load(&path), windows());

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
        let path = std::sync::Arc::new(ModelCatalog::cache_path(dir.path()));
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
        assert_eq!(ModelCatalog::load(&path), windows());
    }
}

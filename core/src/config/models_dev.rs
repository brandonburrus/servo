//! Context windows and prices read from the models.dev catalog, as a fallback
//! behind config.
//!
//! From each model the catalog gives the context window and what it costs: the
//! input and output rates, the cache read and write rates, and the rates a longer
//! prompt pays instead. The catalog is fetched at most once a day into a cache
//! file, and a session reads the cache, never the network, so a lookup cannot slow
//! or fail a turn. A model the cache does not know has an unknown window and no
//! price.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use servo_agent_sdk::{PriceCatalog, Pricing, Rates, Tier};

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

/// What the cache knows: each provider's models, their context windows, and what
/// they charge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelCatalog {
    fetched_at: u64,
    /// When a refresh was last tried, which a failed one still records.
    attempted_at: u64,
    windows: BTreeMap<String, BTreeMap<String, u64>>,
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
        let mut prices = BTreeMap::new();
        for (provider, entry) in providers {
            let Some(models) = entry.get("models").and_then(Value::as_object) else {
                continue;
            };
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
        let prices = cache.get("prices").map(saved_prices).unwrap_or_default();
        Self {
            fetched_at,
            attempted_at,
            windows,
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
    /// lacks windows or priced models (a cache written before prices were kept has
    /// none), or it is older than `max_age`, or it claims to come from the future.
    #[must_use]
    pub fn is_stale(&self, now: SystemTime, max_age: Duration) -> bool {
        let now = now
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.windows.is_empty()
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
mod tests;

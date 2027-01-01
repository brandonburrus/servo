//! What Servo reads from the models.dev catalog, as a fallback behind config: a
//! model's context window, what it costs, and a few facts about it (the field its
//! reasoning arrives in, its effort levels, tool calling, structured output, and
//! image, PDF, and audio input) that fill a capability the config leaves undeclared
//! (ADR-0041, ADR-0053).
//!
//! A price is the input and output rates, the cache read and write rates, and the
//! rates a longer prompt pays instead. The catalog is fetched at most once a day
//! into a cache file, and a session reads the cache, never the network, so a
//! lookup cannot slow or fail a turn. A model or field the cache does not know is
//! unknown: an unknown window stays unknown, an unpriced model has no price, and
//! an unknown fact means the config's default applies.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::helpers::files as private;
use servo_agent_plugin_sdk::{PriceCatalog, Pricing, Rates, ReasoningEcho, ReasoningEffort};

use super::files::replace_cache;
use super::source::published_level;
use super::{DEFAULT_API, MESSAGES_API};

mod raw;

use raw::{Lenient, RawCache, RawCost, RawProvider};

/// Where the catalog is fetched from unless `SERVO_MODELS_DEV_URL` says otherwise.
pub const DEFAULT_URL: &str = "https://models.dev/api.json";

/// The environment variable that names another catalog URL; empty turns the fetch
/// off, which is what a test or an offline machine wants.
pub const URL_VARIABLE: &str = "SERVO_MODELS_DEV_URL";

/// How old the cache may be before a session asks for a fresh one.
pub const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// How long one fetch may take, connection and body together.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// A provider the catalog lists, with what it takes to set it up. It is downloaded, so a
/// person has to agree to where a key would go before one is sent there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogProvider {
    /// What it calls itself.
    pub title: String,
    /// Where it is, which can hold blanks such as `${ACCOUNT}`. `None` when the catalog
    /// does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// The variables that set it up. Not all of them hold a key.
    #[serde(default)]
    pub env: Vec<String>,
    /// The API it speaks.
    pub api: String,
}

/// The largest catalog body read. The real one is about 7 MB (2026-12), so the cap
/// leaves it a little over twice that to grow into.
const MAX_BODY: usize = 16 * 1024 * 1024;

/// The largest cache read back. It is a selection of the catalog, laid out differently.
const MAX_CACHE: u64 = 4 * MAX_BODY as u64;

/// Which facts a cache holds. One written with a lower number lacks some, and is
/// stale until a refresh writes them: 2 added the effort levels and the image and
/// PDF inputs, and 3 the release date, the API a gateway serves the model over, and what
/// it takes to set a provider up, and 4 the name of the model.
const FACTS_VERSION: u64 = 4;

/// The cache's file name under the servo home.
const CACHE_FILE: &str = "models-dev.json";

/// What the catalog says about one model beyond its window. A field the catalog
/// does not state, or that the consulted listings disagree about, is `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFacts {
    /// What the model is called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The field the model's reasoning arrives and is echoed in: only
    /// `reasoning_content` and `reasoning_details` are published, so only those
    /// two ever appear here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_field: Option<ReasoningEcho>,
    /// Whether the model supports tool calling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<bool>,
    /// Whether the model supports structured output. Loosely defined upstream, so a
    /// yes only lets a run that asks for a schema start: Servo checks the answer
    /// itself, and never sends a `response_format` nobody asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<bool>,
    /// The effort levels the model takes, in listed order. Empty is a model whose
    /// thinking has other controls, a switch or a token budget, and so no levels;
    /// one the catalog lists no control for is `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<ReasoningEffort>>,
    /// Whether images are among the model's input modalities: true when listed,
    /// false when other inputs are listed without them, unknown when none are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_input: Option<bool>,
    /// Whether PDFs are, by the same rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf_input: Option<bool>,
    /// Whether audio is, by the same rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_input: Option<bool>,
    /// The most tokens the model can write in one reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    /// When the model came out, as `2026-12-01` or `2026-12`, which sorts by date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<String>,
    /// The API this provider serves the model over, when that is recorded for the model
    /// itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<String>,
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
        let inputs = model
            .get("modalities")
            .and_then(|modalities| modalities.get("input"))
            .and_then(Value::as_array)
            .filter(|inputs| !inputs.is_empty());
        let takes = |kind: &str| {
            inputs.map(|inputs| inputs.iter().any(|input| input.as_str() == Some(kind)))
        };
        Self {
            name: model
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty() && name.len() <= 100)
                .map(|name| name.trim().to_owned()),
            reasoning_field,
            tool_call: model.get("tool_call").and_then(Value::as_bool),
            structured_output: model.get("structured_output").and_then(Value::as_bool),
            efforts: efforts_from(model.get("reasoning_options")),
            image_input: takes("image"),
            pdf_input: takes("pdf"),
            audio_input: takes("audio"),
            max_output_tokens: None,
            released: model
                .get("release_date")
                .and_then(Value::as_str)
                .filter(|date| is_date(date))
                .map(str::to_owned),
            api: model.get("provider").and_then(api_from).map(str::to_owned),
        }
    }

    /// The facts every one of `listings` agrees on, field by field.
    fn agreed(listings: &[&Self]) -> Self {
        fn same<T: PartialEq>(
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
            name: same(listings, |facts| facts.name.clone()),
            reasoning_field: same(listings, |facts| facts.reasoning_field),
            tool_call: same(listings, |facts| facts.tool_call),
            structured_output: same(listings, |facts| facts.structured_output),
            efforts: same(listings, |facts| facts.efforts.clone()),
            image_input: same(listings, |facts| facts.image_input),
            pdf_input: same(listings, |facts| facts.pdf_input),
            audio_input: same(listings, |facts| facts.audio_input),
            max_output_tokens: same(listings, |facts| facts.max_output_tokens),
            released: same(listings, |facts| facts.released.clone()),
            // What one provider serves a model over says nothing about another.
            api: None,
        }
    }
}

/// Whether `date` is a year and a month, and maybe a day, in digits.
fn is_date(date: &str) -> bool {
    let shape: String = date
        .chars()
        .map(|character| {
            if character.is_ascii_digit() {
                '0'
            } else {
                character
            }
        })
        .collect();
    matches!(shape.as_str(), "0000-00-00" | "0000-00")
}

/// The API of a model's own `provider` record, which names the package that speaks it
/// and, where that speaks two, which one.
fn api_from(provider: &Value) -> Option<&'static str> {
    let text = |key: &str| provider.get(key).and_then(Value::as_str);
    let responses = match text("shape") {
        Some("responses") => Some(true),
        Some("completions") => Some(false),
        _ => None,
    };
    let chat = |by_default: bool| {
        Some(if responses.unwrap_or(by_default) {
            super::RESPONSES_API
        } else {
            super::DEFAULT_API
        })
    };
    match text("npm")? {
        "@ai-sdk/anthropic" => Some(super::MESSAGES_API),
        "@ai-sdk/google" => Some(super::GENERATE_CONTENT_API),
        "@ai-sdk/openai" | "@ai-sdk/xai" => chat(true),
        "@ai-sdk/openai-compatible" => chat(false),
        _ => None,
    }
}

/// The levels a `reasoning_options` list names: those of its `effort` entry, none
/// when it has only other controls, and unknown when it is absent or empty. A
/// `null` among the values says that thinking can be turned off, which is not a
/// level.
fn efforts_from(options: Option<&Value>) -> Option<Vec<ReasoningEffort>> {
    let options = options?.as_array().filter(|options| !options.is_empty())?;
    let kind = |option: &Value| {
        option
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let Some(effort) = options
        .iter()
        .find(|option| kind(option).as_deref() == Some("effort"))
    else {
        // Only a control this build knows is one it can say has no levels.
        return options
            .iter()
            .all(|option| matches!(kind(option).as_deref(), Some("toggle" | "budget_tokens")))
            .then(Vec::new);
    };
    let mut levels = Vec::new();
    for value in effort.get("values")?.as_array()? {
        if let Some(level) = value.as_str().and_then(published_level)
            && !levels.contains(&level)
        {
            levels.push(level);
        }
    }
    (!levels.is_empty()).then_some(levels)
}

/// What the cache knows: each provider's models, their context windows, what they
/// charge, and the per-model facts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelCatalog {
    fetched_at: u64,
    /// When a refresh was last tried, which a failed one still records.
    attempted_at: u64,
    /// The [`FACTS_VERSION`] of the build that last tried, or 0 when the file names none.
    attempted_version: u64,
    /// Shared by clones, as the prices are: every config holds the catalog.
    windows: Arc<BTreeMap<String, BTreeMap<String, u64>>>,
    /// Every listed model, windowed or not, so a listing that says nothing about a
    /// field still counts when listings are compared.
    facts: Arc<BTreeMap<String, BTreeMap<String, ModelFacts>>>,
    /// The [`FACTS_VERSION`] of the build that wrote the facts, or 0 for a cache
    /// file that carries none.
    facts_version: u64,
    /// The providers that can be set up, by id.
    providers: Arc<BTreeMap<String, CatalogProvider>>,
    prices: PriceCatalog,
}

impl ModelCatalog {
    /// The catalog kept under the servo home that `env` names, or an empty one when none
    /// is kept there or it cannot be read.
    #[must_use]
    pub fn kept(env: &BTreeMap<String, String>) -> Self {
        super::load::read_catalog(super::load::catalog_cache(env).as_deref())
    }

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
        let catalog: Lenient<BTreeMap<String, Lenient<RawProvider>>> =
            serde_json::from_str(text).map_err(|error| format!("not JSON: {error}"))?;
        let providers = catalog.0.ok_or("not an object of providers")?;
        let mut windows = BTreeMap::new();
        let mut facts = BTreeMap::new();
        let mut services = BTreeMap::new();
        let mut prices = BTreeMap::new();
        for (provider, entry) in providers {
            let Some(entry) = entry.0 else { continue };
            if let Some(known) = entry.known(&provider) {
                services.insert(provider.clone(), known);
            }
            let Some(models) = entry.models.0 else {
                continue;
            };
            let listed: BTreeMap<String, ModelFacts> = models
                .iter()
                // Anything else states nothing, and is not compared with other listings.
                .filter_map(|(id, model)| Some((id, model.0.as_ref()?)))
                .map(|(id, model)| {
                    let stated = Value::Object(model.said.clone());
                    let mut facts = ModelFacts::from_model(&stated);
                    facts.max_output_tokens = model
                        .limit
                        .0
                        .as_ref()
                        .and_then(|limit| limit.output.0)
                        .filter(|limit| *limit > 0);
                    (id.clone(), facts)
                })
                .collect();
            if !listed.is_empty() {
                facts.insert(provider.clone(), listed);
            }
            let known: BTreeMap<String, u64> = models
                .iter()
                .filter_map(|(id, model)| {
                    let window = model.0.as_ref()?.limit.0.as_ref()?.context.0?;
                    (window > 0).then(|| (id.clone(), window))
                })
                .collect();
            if !known.is_empty() {
                windows.insert(provider.clone(), known);
            }
            let listed: BTreeMap<String, Option<Pricing>> = models
                .iter()
                .map(|(id, model)| {
                    let model = model.0.as_ref();
                    let price = model.and_then(|model| model.cost.0.as_ref()?.price());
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
            attempted_version: FACTS_VERSION,
            windows: Arc::new(windows),
            facts: Arc::new(facts),
            facts_version: FACTS_VERSION,
            providers: Arc::new(services),
            prices: PriceCatalog::new(prices),
        })
    }

    /// The cache at `path`; absent or unreadable is an empty cache, never an error.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        Self::parsed(path).with_attempt(path)
    }

    /// The same, told of the last attempt to fetch a catalog for the cache at `path`.
    pub(super) fn with_attempt(mut self, path: &Path) -> Self {
        let attempt = private::read_json::<Attempt>(&attempt_path(path), 1024);
        // An older build keeps its own in the cache.
        if let Ok(Some(attempt)) = attempt
            && attempt.at >= self.attempted_at
        {
            self.attempted_at = attempt.at;
            self.attempted_version = attempt.version;
        }
        self
    }

    /// Whether nothing was read.
    pub(super) fn is_blank(&self) -> bool {
        *self == Self::default()
    }

    /// The cache at `path` as that file alone says.
    pub(super) fn parsed(path: &Path) -> Self {
        let Ok(Some(text)) = private::read_text(path, MAX_CACHE) else {
            return Self::default();
        };
        let Ok(Lenient(Some(cache))) = serde_json::from_str::<Lenient<RawCache>>(&text) else {
            return Self::default();
        };
        let windows = serde_json::from_value(cache.windows).unwrap_or_default();
        let facts: Option<BTreeMap<_, _>> = cache
            .facts
            .and_then(|facts| serde_json::from_value(facts).ok());
        Self {
            fetched_at: cache.fetched_at.0.unwrap_or(0),
            attempted_at: cache.attempted_at.0.unwrap_or(0),
            attempted_version: cache.attempted_version.0.unwrap_or(0),
            windows: Arc::new(windows),
            // This build keeps no more than it knows of, whatever a newer one wrote.
            facts_version: match &facts {
                Some(_) => cache.facts_version.0.unwrap_or(1).min(FACTS_VERSION),
                None => 0,
            },
            facts: Arc::new(facts.unwrap_or_default()),
            providers: Arc::new(
                cache
                    .providers
                    .and_then(|providers| serde_json::from_value(providers).ok())
                    .unwrap_or_default(),
            ),
            prices: PriceCatalog::new(
                cache
                    .prices
                    .0
                    .into_iter()
                    .flatten()
                    .filter_map(|(provider, models)| Some((provider, models.0?)))
                    .filter(|(_, models)| !models.is_empty())
                    .map(|(provider, models)| {
                        let price = |cost: Lenient<RawCost>| cost.0.and_then(|cost| cost.price());
                        let models = models.into_iter().map(|(id, cost)| (id, price(cost)));
                        (provider, models.collect())
                    })
                    .collect(),
            ),
        }
    }

    /// Write the cache to `path`, replacing any earlier one in one rename.
    ///
    /// # Errors
    ///
    /// The I/O error that stopped it; the old cache is then left as it was.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut cache = Map::new();
        cache.insert("fetched_at".to_owned(), Value::from(self.fetched_at));
        cache.insert("attempted_at".to_owned(), Value::from(self.attempted_at));
        cache.insert(
            "attempted_version".to_owned(),
            Value::from(self.attempted_version),
        );
        cache.insert(
            "windows".to_owned(),
            serde_json::to_value(self.windows.as_ref()).unwrap_or_default(),
        );
        // Written only when it was read or fetched: saving an old cache to record an
        // attempt must not make it look like one that already has the facts.
        if self.facts_version > 0 {
            cache.insert("facts_version".to_owned(), Value::from(self.facts_version));
            cache.insert(
                "facts".to_owned(),
                serde_json::to_value(self.facts.as_ref()).unwrap_or_default(),
            );
            cache.insert(
                "providers".to_owned(),
                serde_json::to_value(self.providers.as_ref()).unwrap_or_default(),
            );
        }
        cache.insert("prices".to_owned(), saved_prices_value(&self.prices));
        replace_cache(path, Value::Object(cache).to_string().as_bytes())
    }

    /// The providers that can be set up from what the catalog says of them, by id.
    pub fn providers(&self) -> impl Iterator<Item = (&str, &CatalogProvider)> {
        self.providers
            .iter()
            .map(|(id, provider)| (id.as_str(), provider))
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
            return own.clone();
        }
        let listings: Vec<&ModelFacts> = self
            .facts
            .values()
            .filter_map(|models| models.get(model))
            .collect();
        ModelFacts::agreed(&listings)
    }

    /// The API of each model the provider the catalog calls `provider` records one for.
    pub(crate) fn apis(&self, provider: &str) -> BTreeMap<String, String> {
        let models = self
            .facts
            .get(provider)
            .into_iter()
            .flat_map(|own| own.iter());
        models
            .filter_map(|(id, facts)| Some((id.clone(), facts.api.clone()?)))
            .collect()
    }

    /// Every model the provider the catalog calls `provider` serves, with its facts.
    pub fn models(&self, provider: &str) -> impl Iterator<Item = (&str, &ModelFacts)> {
        let models = self
            .facts
            .get(provider)
            .into_iter()
            .flat_map(|own| own.iter());
        models.map(|(id, facts)| (id.as_str(), facts))
    }

    /// The provider the catalog calls `id`, when it can be set up.
    pub(crate) fn provider(&self, id: &str) -> Option<&CatalogProvider> {
        self.providers.get(id)
    }

    /// Whether it lists no model, as before the first refresh.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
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
    /// not by every session. An attempt of a build that reads fewer facts does not
    /// count, so an update of Servo has them from its first session on.
    #[must_use]
    pub fn refresh_due(&self, now: SystemTime, max_age: Duration) -> bool {
        let now = now
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let tried_recently = self.attempted_version >= FACTS_VERSION
            && self.attempted_at <= now
            && now - self.attempted_at <= max_age.as_secs();
        self.is_stale(UNIX_EPOCH + Duration::from_secs(now), max_age) && !tried_recently
    }

    /// Whether a session should ask for a fresh catalog: there is none, or it
    /// lacks windows, priced models, or facts (a cache an older build wrote has
    /// fewer), or it is older than `max_age`, or it claims to
    /// come from the future.
    #[must_use]
    pub fn is_stale(&self, now: SystemTime, max_age: Duration) -> bool {
        let now = now
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.windows.is_empty()
            || self.facts_version < FACTS_VERSION
            || self.prices.is_empty()
            || self.fetched_at > now
            || now - self.fetched_at > max_age.as_secs()
    }
}

impl RawProvider {
    /// What it takes to set the provider `id` up. One whose package is its own is taken to
    /// speak what most do, and its address is asked for when the catalog has none.
    fn known(&self, id: &str) -> Option<CatalogProvider> {
        let text = |key: &str| self.said.get(key).and_then(Value::as_str);
        let shown = |text: &&str| !text.is_empty() && !text.chars().any(char::is_control);
        let base_url = text("api").filter(shown);
        let api = match text("npm")? {
            "@ai-sdk/anthropic" => MESSAGES_API,
            _ => DEFAULT_API,
        };
        let env = self.said.get("env").and_then(Value::as_array);
        Some(CatalogProvider {
            title: text("name").filter(shown).unwrap_or(id).to_owned(),
            base_url: base_url.map(str::to_owned),
            env: env
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(shown)
                .map(str::to_owned)
                .collect(),
            api: api.to_owned(),
        })
    }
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

/// The last try to fetch a catalog, whether it succeeded or not.
#[derive(Serialize, Deserialize)]
struct Attempt {
    at: u64,
    /// The [`FACTS_VERSION`] of the build that tried.
    version: u64,
}

/// Where the last try is kept, beside the cache at `path`.
fn attempt_path(path: &Path) -> PathBuf {
    path.with_extension("attempt.json")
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
    // It has a file of its own, so the cache is only ever replaced by a newer catalog.
    let attempt = attempt_path(path);
    tokio::task::spawn_blocking(move || {
        let said = Attempt {
            at: now_secs,
            version: FACTS_VERSION,
        };
        let bytes = serde_json::to_vec(&said).unwrap_or_default();
        let _ = replace_cache(&attempt, &bytes);
    })
    .await
    .map_err(|error| format!("the catalog cache did not finish: {error}"))?;

    // Not the providers' client, which follows no redirect to another origin. This
    // request carries no key, and a catalog may move.
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(
            crate::provider::CONNECT_TIMEOUT_S,
        ))
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(url)
        .timeout(FETCH_TIMEOUT)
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
    let save_path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let text = std::str::from_utf8(&body).map_err(|_| "the catalog is not text".to_owned())?;
        let catalog = ModelCatalog::from_catalog(text, now_secs)?;
        if catalog.windows.is_empty() && catalog.prices.is_empty() {
            return Err("the catalog lists no context windows or prices".to_owned());
        }
        catalog
            .save(&save_path)
            .map_err(|error| format!("the cache could not be written: {error}"))
    })
    .await
    .map_err(|error| format!("the catalog refresh did not finish: {error}"))?
}

#[cfg(test)]
mod tests;

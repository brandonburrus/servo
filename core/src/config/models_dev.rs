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

use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_sdk::{PriceCatalog, Pricing, Rates, ReasoningEcho, ReasoningEffort, Tier};

use super::files::replace_cache;
use super::source::published_level;
use super::{DEFAULT_API, MESSAGES_API};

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
        let Providers(providers) = serde_json::from_str(text).map_err(|error| {
            if error.to_string().contains("an object of providers") {
                "not an object of providers".to_owned()
            } else {
                format!("not JSON: {error}")
            }
        })?;
        let mut windows = BTreeMap::new();
        let mut facts = BTreeMap::new();
        let mut services = BTreeMap::new();
        let mut prices = BTreeMap::new();
        for (provider, entry) in providers {
            let Some(entry) = entry else { continue };
            if let Some(known) = entry.known(&provider) {
                services.insert(provider.clone(), known);
            }
            let Some(models) = entry.models else { continue };
            let listed: BTreeMap<String, ModelFacts> = models
                .iter()
                .filter(|(_, model)| model.is_object)
                .map(|(id, model)| {
                    let stated = Value::Object(model.facts.clone());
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
                    let window = model.limit.0.as_ref()?.context.0?;
                    (window > 0).then(|| (id.clone(), window))
                })
                .collect();
            if !known.is_empty() {
                windows.insert(provider.clone(), known);
            }
            let listed: BTreeMap<String, Option<Pricing>> = models
                .iter()
                .map(|(id, model)| {
                    let price = model.cost.0.as_ref().and_then(cost_from_catalog);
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
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(cache) = serde_json::from_str::<RawCache>(&text) else {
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
            facts_version: match &facts {
                Some(_) => cache.facts_version.0.unwrap_or(1),
                None => 0,
            },
            facts: Arc::new(facts.unwrap_or_default()),
            providers: Arc::new(
                cache
                    .providers
                    .and_then(|providers| serde_json::from_value(providers).ok())
                    .unwrap_or_default(),
            ),
            prices: cache.prices.0,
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

/// A catalog root: provider id to provider entry. A non-object root is the
/// only data-shape error; every malformed provider or model field below is
/// skipped the way a DOM lookup would have skipped it.
struct Providers(Vec<(String, Option<RawProvider>)>);

impl<'de> Deserialize<'de> for Providers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ProvidersVisitor;

        impl<'de> Visitor<'de> for ProvidersVisitor {
            type Value = Providers;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an object of providers")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut providers = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = map.next_value::<OptionalMap<RawProvider>>()?;
                    providers.push((key, value.0));
                }
                Ok(Providers(providers))
            }
        }

        deserializer.deserialize_map(ProvidersVisitor)
    }
}

#[derive(Default)]
struct RawProvider {
    models: Option<BTreeMap<String, RawModel>>,
    /// Its `name`, `api`, `env`, and `npm`, as the catalog wrote them.
    said: Map<String, Value>,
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

impl<'de> Deserialize<'de> for RawProvider {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ProviderVisitor;

        impl<'de> Visitor<'de> for ProviderVisitor {
            type Value = RawProvider;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a provider object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut provider = RawProvider::default();
                while let Some(key) = map.next_key::<String>()? {
                    if key == "models" {
                        provider.models = map
                            .next_value::<OptionalMap<BTreeMap<String, LenientModel>>>()?
                            .0
                            .map(|models| {
                                models
                                    .into_iter()
                                    .map(|(id, model)| (id, model.0))
                                    .collect()
                            });
                    } else if matches!(key.as_str(), "name" | "api" | "env" | "npm") {
                        provider.said.insert(key, map.next_value::<Value>()?);
                    } else {
                        let _ = map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(provider)
            }
        }

        deserializer.deserialize_map(ProviderVisitor)
    }
}

#[derive(Default)]
struct RawModel {
    limit: OptionalMap<RawLimit>,
    cost: OptionalMap<RawCost>,
    /// The keys [`ModelFacts`] reads, kept as the catalog wrote them.
    facts: Map<String, Value>,
    /// Whether the listing was an object at all; anything else states nothing
    /// and is not compared with other listings.
    is_object: bool,
}

impl<'de> Deserialize<'de> for RawModel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ModelVisitor;

        impl<'de> Visitor<'de> for ModelVisitor {
            type Value = RawModel;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a model object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut model = RawModel {
                    is_object: true,
                    ..RawModel::default()
                };
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "name" | "interleaved" | "tool_call" | "structured_output"
                        | "modalities" | "reasoning_options" | "release_date" | "provider" => {
                            model.facts.insert(key, map.next_value::<Value>()?);
                        }
                        "limit" => {
                            model.limit = map.next_value::<OptionalMap<RawLimit>>()?;
                        }
                        "cost" => {
                            model.cost = map.next_value::<OptionalMap<RawCost>>()?;
                        }
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(model)
            }
        }

        deserializer.deserialize_map(ModelVisitor)
    }
}

#[derive(Default)]
struct LenientModel(RawModel);

impl<'de> Deserialize<'de> for LenientModel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ModelValueVisitor;

        impl<'de> Visitor<'de> for ModelValueVisitor {
            type Value = LenientModel;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a model entry")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                Ok(LenientModel(RawModel::deserialize(
                    MapAccessDeserializer::new(map),
                )?))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(LenientModel::default())
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(LenientModel::default())
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(LenientModel::default())
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(LenientModel::default())
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(LenientModel::default())
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(LenientModel::default())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientModel::default())
            }
        }

        deserializer.deserialize_any(ModelValueVisitor)
    }
}

/// A field that only has meaning when the JSON is an object; anything else is
/// absent instead of an error.
#[derive(Default)]
struct OptionalMap<T>(Option<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for OptionalMap<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OptionalMapVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for OptionalMapVisitor<T> {
            type Value = OptionalMap<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any value")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                Ok(OptionalMap(Some(T::deserialize(
                    MapAccessDeserializer::new(map),
                )?)))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(OptionalMap(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(OptionalMap(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(OptionalMap(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(OptionalMap(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(OptionalMap(None))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(OptionalMap(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(OptionalMap(None))
            }
        }

        deserializer.deserialize_any(OptionalMapVisitor(std::marker::PhantomData))
    }
}

#[derive(Default)]
struct RawLimit {
    context: LenientU64,
    output: LenientU64,
}

impl<'de> Deserialize<'de> for RawLimit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LimitVisitor;

        impl<'de> Visitor<'de> for LimitVisitor {
            type Value = RawLimit;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a limit object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut limit = RawLimit::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "context" => limit.context = map.next_value()?,
                        "output" => limit.output = map.next_value()?,
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(limit)
            }
        }

        deserializer.deserialize_map(LimitVisitor)
    }
}

#[derive(Default)]
struct RawCost {
    input: LenientF64,
    output: LenientF64,
    cache_read: Option<LenientF64>,
    cache_write: Option<LenientF64>,
    tiers: Option<LenientTiers>,
}

impl<'de> Deserialize<'de> for RawCost {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CostVisitor;

        impl<'de> Visitor<'de> for CostVisitor {
            type Value = RawCost;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a cost object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut cost = RawCost::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "input" => cost.input = map.next_value()?,
                        "output" => cost.output = map.next_value()?,
                        "cache_read" => cost.cache_read = Some(map.next_value()?),
                        "cache_write" => cost.cache_write = Some(map.next_value()?),
                        "tiers" => cost.tiers = Some(map.next_value()?),
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(cost)
            }
        }

        deserializer.deserialize_map(CostVisitor)
    }
}

struct LenientTiers(Option<Vec<RawTier>>);

impl<'de> Deserialize<'de> for LenientTiers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TiersVisitor;

        impl<'de> Visitor<'de> for TiersVisitor {
            type Value = LenientTiers;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a list of tiers")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut tiers = Vec::new();
                let mut valid = true;
                while let Some(tier) = seq.next_element::<OptionalMap<RawTier>>()? {
                    match tier.0 {
                        Some(tier) if valid => tiers.push(tier),
                        _ => valid = false,
                    }
                }
                Ok(LenientTiers(valid.then_some(tiers)))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(LenientTiers(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(LenientTiers(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(LenientTiers(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(LenientTiers(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(LenientTiers(None))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(LenientTiers(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                let _ = IgnoredAny::deserialize(MapAccessDeserializer::new(map))?;
                Ok(LenientTiers(None))
            }
        }

        deserializer.deserialize_any(TiersVisitor)
    }
}

#[derive(Default)]
struct RawTier {
    tier: OptionalMap<RawTierSpec>,
    input: LenientF64,
    output: LenientF64,
    cache_read: Option<LenientF64>,
    cache_write: Option<LenientF64>,
}

impl<'de> Deserialize<'de> for RawTier {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TierVisitor;

        impl<'de> Visitor<'de> for TierVisitor {
            type Value = RawTier;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a tier object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut tier = RawTier::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "tier" => tier.tier = map.next_value()?,
                        "input" => tier.input = map.next_value()?,
                        "output" => tier.output = map.next_value()?,
                        "cache_read" => tier.cache_read = Some(map.next_value()?),
                        "cache_write" => tier.cache_write = Some(map.next_value()?),
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(tier)
            }
        }

        deserializer.deserialize_map(TierVisitor)
    }
}

#[derive(Default)]
struct RawTierSpec {
    kind: LenientString,
    size: LenientU64,
}

impl<'de> Deserialize<'de> for RawTierSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TierSpecVisitor;

        impl<'de> Visitor<'de> for TierSpecVisitor {
            type Value = RawTierSpec;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a tier selector")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut spec = RawTierSpec::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "type" => spec.kind = map.next_value()?,
                        "size" => spec.size = map.next_value()?,
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(spec)
            }
        }

        deserializer.deserialize_map(TierSpecVisitor)
    }
}

#[derive(Default)]
struct LenientF64(Option<f64>);

impl<'de> Deserialize<'de> for LenientF64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NumberVisitor;

        impl<'de> Visitor<'de> for NumberVisitor {
            type Value = LenientF64;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any value")
            }

            fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
                Ok(LenientF64(Some(value)))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(LenientF64(Some(value as f64)))
            }
            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(LenientF64(Some(value as f64)))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(LenientF64(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(LenientF64(None))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(LenientF64(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientF64(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while let Some(key) = map.next_key::<IgnoredAny>()? {
                    let _ = map.next_value::<IgnoredAny>()?;
                    let _ = key;
                }
                Ok(LenientF64(None))
            }
        }

        deserializer.deserialize_any(NumberVisitor)
    }
}

#[derive(Default)]
struct LenientU64(Option<u64>);

impl<'de> Deserialize<'de> for LenientU64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct U64Visitor;

        impl<'de> Visitor<'de> for U64Visitor {
            type Value = LenientU64;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any value")
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(LenientU64(Some(value)))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(LenientU64(u64::try_from(value).ok()))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(LenientU64(None))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(LenientU64(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(LenientU64(None))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(LenientU64(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientU64(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_key::<IgnoredAny>()?.is_some() {
                    let _ = map.next_value::<IgnoredAny>()?;
                }
                Ok(LenientU64(None))
            }
        }

        deserializer.deserialize_any(U64Visitor)
    }
}

#[derive(Default)]
struct LenientString(Option<String>);

impl<'de> Deserialize<'de> for LenientString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StringVisitor;

        impl<'de> Visitor<'de> for StringVisitor {
            type Value = LenientString;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any value")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(LenientString(Some(value.to_owned())))
            }
            fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
                Ok(LenientString(Some(value)))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(LenientString(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(LenientString(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(LenientString(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(LenientString(None))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(LenientString(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientString(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while map.next_key::<IgnoredAny>()?.is_some() {
                    let _ = map.next_value::<IgnoredAny>()?;
                }
                Ok(LenientString(None))
            }
        }

        deserializer.deserialize_any(StringVisitor)
    }
}

fn rates_from_parts(
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<Option<f64>>,
    cache_write: Option<Option<f64>>,
) -> Option<Rates> {
    let cache_read = cache_read.map_or(Some(None), |rate| rate.map(Some));
    let cache_write = cache_write.map_or(Some(None), |rate| rate.map(Some));
    Rates::per_mtok(input?, output?, cache_read?, cache_write?).ok()
}

/// A price from a catalog cost object. A malformed rate or tier makes the whole
/// listing unusable, so an unreadable tier cannot silently understate a price.
fn cost_from_catalog(cost: &RawCost) -> Option<Pricing> {
    let tiers = match &cost.tiers {
        None => Vec::new(),
        Some(LenientTiers(None)) => return None,
        Some(LenientTiers(Some(tiers))) => tiers
            .iter()
            .map(|tier| {
                let spec = tier.tier.0.as_ref()?;
                let kind = spec.kind.0.as_deref()?;
                if kind != "context" {
                    return None;
                }
                let size = spec.size.0.filter(|size| *size > 0)?;
                Some(Tier::new(
                    size,
                    rates_from_parts(
                        tier.input.0,
                        tier.output.0,
                        tier.cache_read.as_ref().map(|rate| rate.0),
                        tier.cache_write.as_ref().map(|rate| rate.0),
                    )?,
                ))
            })
            .collect::<Option<Vec<_>>>()?,
    };
    let rates = rates_from_parts(
        cost.input.0,
        cost.output.0,
        cost.cache_read.as_ref().map(|rate| rate.0),
        cost.cache_write.as_ref().map(|rate| rate.0),
    )?;
    Some(Pricing::new(rates).with_tiers(tiers))
}

/// The cache file's root, read without building a DOM for the whole file.
#[derive(Default)]
struct RawCache {
    fetched_at: LenientU64,
    attempted_at: LenientU64,
    attempted_version: LenientU64,
    windows: Value,
    facts: Option<Value>,
    facts_version: LenientU64,
    providers: Option<Value>,
    prices: SavedPrices,
}

impl<'de> Deserialize<'de> for RawCache {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CacheVisitor;

        impl<'de> Visitor<'de> for CacheVisitor {
            type Value = RawCache;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a cache object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut cache = RawCache::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "fetched_at" => cache.fetched_at = map.next_value()?,
                        "attempted_at" => cache.attempted_at = map.next_value()?,
                        "attempted_version" => {
                            cache.attempted_version = map.next_value()?;
                        }
                        "facts_version" => cache.facts_version = map.next_value()?,
                        "windows" => cache.windows = map.next_value()?,
                        "facts" => cache.facts = Some(map.next_value()?),
                        "providers" => cache.providers = Some(map.next_value()?),
                        "prices" => cache.prices = map.next_value()?,
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(cache)
            }
        }

        deserializer.deserialize_map(CacheVisitor)
    }
}

/// Saved prices: provider -> model -> price or null. A provider that is not an
/// object is skipped; a model that cannot be read is still listed as null so its
/// veto survives a round trip.
#[derive(Default)]
struct SavedPrices(PriceCatalog);

impl<'de> Deserialize<'de> for SavedPrices {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SavedPricesVisitor;

        impl<'de> Visitor<'de> for SavedPricesVisitor {
            type Value = SavedPrices;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("saved prices")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut providers = BTreeMap::new();
                while let Some(provider) = map.next_key::<String>()? {
                    let models = map.next_value::<OptionalMap<BTreeMap<String, SavedPrice>>>()?;
                    if let Some(models) = models.0 {
                        let listed: BTreeMap<String, Option<Pricing>> = models
                            .into_iter()
                            .map(|(id, price)| (id, price.0))
                            .collect();
                        if !listed.is_empty() {
                            providers.insert(provider, listed);
                        }
                    }
                }
                Ok(SavedPrices(PriceCatalog::new(providers)))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(SavedPrices::default())
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(SavedPrices::default())
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(SavedPrices::default())
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(SavedPrices::default())
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(SavedPrices::default())
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(SavedPrices::default())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(SavedPrices::default())
            }
        }

        deserializer.deserialize_any(SavedPricesVisitor)
    }
}

struct SavedPrice(Option<Pricing>);

impl<'de> Deserialize<'de> for SavedPrice {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SavedPriceVisitor;

        impl<'de> Visitor<'de> for SavedPriceVisitor {
            type Value = SavedPrice;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a saved price")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                let cost = RawSavedCost::deserialize(MapAccessDeserializer::new(map))?;
                Ok(SavedPrice(cost_from_saved(&cost)))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(SavedPrice(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(SavedPrice(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(SavedPrice(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(SavedPrice(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(SavedPrice(None))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(SavedPrice(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(SavedPrice(None))
            }
        }

        deserializer.deserialize_any(SavedPriceVisitor)
    }
}

#[derive(Default)]
struct RawSavedCost {
    input: LenientF64,
    output: LenientF64,
    cache_read: Option<LenientF64>,
    cache_write: Option<LenientF64>,
    tiers: Option<SavedTiers>,
}

impl<'de> Deserialize<'de> for RawSavedCost {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SavedCostVisitor;

        impl<'de> Visitor<'de> for SavedCostVisitor {
            type Value = RawSavedCost;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a saved cost object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut cost = RawSavedCost::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "input" => cost.input = map.next_value()?,
                        "output" => cost.output = map.next_value()?,
                        "cache_read" => cost.cache_read = Some(map.next_value()?),
                        "cache_write" => cost.cache_write = Some(map.next_value()?),
                        "tiers" => cost.tiers = Some(map.next_value()?),
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(cost)
            }
        }

        deserializer.deserialize_map(SavedCostVisitor)
    }
}

struct SavedTiers(Option<Vec<RawSavedTier>>);

impl<'de> Deserialize<'de> for SavedTiers {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SavedTiersVisitor;

        impl<'de> Visitor<'de> for SavedTiersVisitor {
            type Value = SavedTiers;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a list of saved tiers")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut tiers = Vec::new();
                let mut valid = true;
                while let Some(tier) = seq.next_element::<OptionalMap<RawSavedTier>>()? {
                    match tier.0 {
                        Some(tier) if valid => tiers.push(tier),
                        _ => valid = false,
                    }
                }
                Ok(SavedTiers(valid.then_some(tiers)))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(SavedTiers(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(SavedTiers(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(SavedTiers(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(SavedTiers(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(SavedTiers(None))
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(SavedTiers(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                let _ = IgnoredAny::deserialize(MapAccessDeserializer::new(map))?;
                Ok(SavedTiers(None))
            }
        }

        deserializer.deserialize_any(SavedTiersVisitor)
    }
}

#[derive(Default)]
struct RawSavedTier {
    over: LenientU64,
    input: LenientF64,
    output: LenientF64,
    cache_read: Option<LenientF64>,
    cache_write: Option<LenientF64>,
}

impl<'de> Deserialize<'de> for RawSavedTier {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SavedTierVisitor;

        impl<'de> Visitor<'de> for SavedTierVisitor {
            type Value = RawSavedTier;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a saved tier object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut tier = RawSavedTier::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "over" => tier.over = map.next_value()?,
                        "input" => tier.input = map.next_value()?,
                        "output" => tier.output = map.next_value()?,
                        "cache_read" => tier.cache_read = Some(map.next_value()?),
                        "cache_write" => tier.cache_write = Some(map.next_value()?),
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(tier)
            }
        }

        deserializer.deserialize_map(SavedTierVisitor)
    }
}

fn cost_from_saved(cost: &RawSavedCost) -> Option<Pricing> {
    let tiers = match &cost.tiers {
        None => Vec::new(),
        Some(SavedTiers(None)) => return None,
        Some(SavedTiers(Some(tiers))) => tiers
            .iter()
            .map(|tier| {
                Some(Tier::new(
                    tier.over.0?,
                    rates_from_parts(
                        tier.input.0,
                        tier.output.0,
                        tier.cache_read.as_ref().map(|rate| rate.0),
                        tier.cache_write.as_ref().map(|rate| rate.0),
                    )?,
                ))
            })
            .collect::<Option<Vec<_>>>()?,
    };
    let rates = rates_from_parts(
        cost.input.0,
        cost.output.0,
        cost.cache_read.as_ref().map(|rate| rate.0),
        cost.cache_write.as_ref().map(|rate| rate.0),
    )?;
    Some(Pricing::new(rates).with_tiers(tiers))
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
    // Reading, parsing, and writing the multi-megabyte cache is blocking work, so
    // it runs on the blocking pool instead of the runtime thread.
    let cache_path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut held = ModelCatalog::load(&cache_path);
        held.attempted_at = now_secs;
        held.attempted_version = FACTS_VERSION;
        let _ = held.save(&cache_path);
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

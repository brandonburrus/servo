//! Token prices, as the config and the models.dev catalog state them and a plugin
//! reads them.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::protocol::{CacheTtl, Usage};

const MICROS_PER_USD: f64 = 1_000_000.0;
/// `tokens * micros_per_mtok` is in micro-USD times a million tokens, so a cost in
/// USD divides by a million for each.
const COST_DIVISOR: f64 = 1.0e12;

/// One set of rates, in micro-USD per million tokens.
///
/// Fixed-point rather than `f64` so the table that carries it can be compared and
/// hashed like the rest of what the host hands a plugin ([`HostContext`] derives
/// `Eq`). A micro-USD per million tokens is a ten-thousandth of a cent per
/// billion tokens, far below any price a provider publishes.
///
/// [`HostContext`]: crate::HostContext
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rates {
    /// Micro-USD charged per million input tokens.
    pub input_micros_per_mtok: u64,
    /// Micro-USD charged per million output tokens.
    pub output_micros_per_mtok: u64,
    /// Micro-USD charged per million input tokens read from the provider's prompt
    /// cache; `None` charges them at the input rate.
    pub cache_read_micros_per_mtok: Option<u64>,
    /// Micro-USD charged per million input tokens written into the provider's prompt
    /// cache; `None` charges them at the input rate.
    pub cache_write_micros_per_mtok: Option<u64>,
    /// Whether the owner stated the cache write rate, which then holds however long a
    /// write lasts.
    pub cache_write_stated: bool,
}

impl Rates {
    /// Rates stated the way providers publish them: USD per million tokens.
    ///
    /// Each must be finite and not negative; `0` is valid and means free. A rate is
    /// rounded to the nearest micro-USD. A cache rate left out is charged at the
    /// input rate.
    pub fn per_mtok(
        input_usd: f64,
        output_usd: f64,
        cache_read_usd: Option<f64>,
        cache_write_usd: Option<f64>,
    ) -> Result<Self, PricingError> {
        Ok(Self {
            input_micros_per_mtok: micros("input", input_usd)?,
            output_micros_per_mtok: micros("output", output_usd)?,
            cache_read_micros_per_mtok: cache_read_usd
                .map(|usd| micros("cache read", usd))
                .transpose()?,
            cache_write_micros_per_mtok: cache_write_usd
                .map(|usd| micros("cache write", usd))
                .transpose()?,
            cache_write_stated: false,
        })
    }

    /// What a cache read is charged, in micro-USD per million tokens: its own rate,
    /// or the input rate when it has none.
    #[must_use]
    pub fn cache_read_micros(&self) -> u64 {
        self.cache_read_micros_per_mtok
            .unwrap_or(self.input_micros_per_mtok)
    }

    /// What a cache write that lasts `ttl` is charged, in micro-USD per million tokens:
    /// its own rate, or the input rate when it has none.
    ///
    /// One that lasts an hour is charged twice the input rate, which is what Anthropic
    /// asks. A catalog has only the rate of the short one.
    #[must_use]
    pub fn cache_write_micros(&self, ttl: Option<CacheTtl>) -> u64 {
        if ttl == Some(CacheTtl::OneHour) && !self.cache_write_stated {
            return self.input_micros_per_mtok.saturating_mul(2);
        }
        self.cache_write_micros_per_mtok
            .unwrap_or(self.input_micros_per_mtok)
    }

    /// The input rate in USD per million tokens.
    #[must_use]
    pub fn input_per_mtok(&self) -> f64 {
        usd(self.input_micros_per_mtok)
    }

    /// The output rate in USD per million tokens.
    #[must_use]
    pub fn output_per_mtok(&self) -> f64 {
        usd(self.output_micros_per_mtok)
    }

    /// The cache read rate in USD per million tokens, when it has its own.
    #[must_use]
    pub fn cache_read_per_mtok(&self) -> Option<f64> {
        self.cache_read_micros_per_mtok.map(usd)
    }

    /// The cache write rate in USD per million tokens, when it has its own.
    #[must_use]
    pub fn cache_write_per_mtok(&self) -> Option<f64> {
        self.cache_write_micros_per_mtok.map(usd)
    }

    /// Input and output rates in micro-dollars per million tokens, with no cache rates.
    #[must_use]
    pub const fn new(input_micros_per_mtok: u64, output_micros_per_mtok: u64) -> Self {
        Self {
            input_micros_per_mtok,
            output_micros_per_mtok,
            cache_read_micros_per_mtok: None,
            cache_write_micros_per_mtok: None,
            cache_write_stated: false,
        }
    }

    with_fields!(
        with_cache_read_micros_per_mtok => cache_read_micros_per_mtok: Option<u64>,
        with_cache_write_micros_per_mtok => cache_write_micros_per_mtok: Option<u64>,
        with_cache_write_stated => cache_write_stated: bool,
    );
}

/// The rates a request pays once its input is larger than `over_input_tokens`.
///
/// A provider that charges more for a long prompt charges every token of that
/// request at the higher rate, so a tier replaces the base rates for the whole
/// request rather than adding a band above its threshold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tier {
    /// A request whose `input_tokens` is more than this is charged at `rates`.
    pub over_input_tokens: u64,
    /// What such a request is charged.
    pub rates: Rates,
}

impl Tier {
    /// `rates` for a request over `over_input_tokens` input tokens.
    #[must_use]
    pub const fn new(over_input_tokens: u64, rates: Rates) -> Self {
        Self {
            over_input_tokens,
            rates,
        }
    }
}

/// Cache rates stated apart from the input and output rates they refine.
///
/// A rate left as `None` is not stated, so whatever else prices the model decides it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CacheRates {
    /// Micro-USD per million cache read tokens.
    pub read_micros_per_mtok: Option<u64>,
    /// Micro-USD per million cache write tokens.
    pub write_micros_per_mtok: Option<u64>,
}

impl CacheRates {
    /// Cache rates stated in USD per million tokens; each must be finite and not
    /// negative, and `0` means free.
    pub fn per_mtok(read_usd: Option<f64>, write_usd: Option<f64>) -> Result<Self, PricingError> {
        Ok(Self {
            read_micros_per_mtok: read_usd.map(|usd| micros("cache read", usd)).transpose()?,
            write_micros_per_mtok: write_usd
                .map(|usd| micros("cache write", usd))
                .transpose()?,
        })
    }

    /// Whether neither rate is stated.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.read_micros_per_mtok.is_none() && self.write_micros_per_mtok.is_none()
    }

    /// These rates where they are stated, and `fallback`'s where they are not.
    #[must_use]
    pub fn or(self, fallback: Self) -> Self {
        Self {
            read_micros_per_mtok: self.read_micros_per_mtok.or(fallback.read_micros_per_mtok),
            write_micros_per_mtok: self
                .write_micros_per_mtok
                .or(fallback.write_micros_per_mtok),
        }
    }

    /// `rates` with the cache rates stated here in place of its own.
    fn applied_to(self, rates: Rates) -> Rates {
        Rates {
            cache_read_micros_per_mtok: self
                .read_micros_per_mtok
                .or(rates.cache_read_micros_per_mtok),
            cache_write_micros_per_mtok: self
                .write_micros_per_mtok
                .or(rates.cache_write_micros_per_mtok),
            cache_write_stated: self.write_micros_per_mtok.is_some() || rates.cache_write_stated,
            ..rates
        }
    }

    with_fields!(
        with_read_micros_per_mtok => read_micros_per_mtok: Option<u64>,
        with_write_micros_per_mtok => write_micros_per_mtok: Option<u64>,
    );
}

/// What a model charges: its base rates, and the rates a longer prompt pays instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pricing {
    rates: Rates,
    /// Ascending by threshold, one per threshold.
    tiers: Arc<[Tier]>,
}

impl Pricing {
    /// A flat price with these rates and no tiers.
    #[must_use]
    pub fn new(rates: Rates) -> Self {
        Self {
            rates,
            tiers: Arc::from(Vec::new()),
        }
    }

    /// Prices stated the way providers publish them: USD per million tokens.
    ///
    /// Each must be finite and not negative; `0` is valid and means free. A rate is
    /// rounded to the nearest micro-USD. The cache rates are the input rate until
    /// [`with_cache_rates`](Self::with_cache_rates) says otherwise.
    pub fn per_mtok(input_usd: f64, output_usd: f64) -> Result<Self, PricingError> {
        Ok(Self::new(Rates::per_mtok(
            input_usd, output_usd, None, None,
        )?))
    }

    /// This price with `tiers` for a longer prompt.
    ///
    /// Held in ascending order of threshold, whatever order they arrive in. Two
    /// tiers with one threshold cannot both apply, so the later replaces the earlier.
    #[must_use]
    pub fn with_tiers(mut self, tiers: impl IntoIterator<Item = Tier>) -> Self {
        let by_threshold: BTreeMap<u64, Tier> = tiers
            .into_iter()
            .map(|tier| (tier.over_input_tokens, tier))
            .collect();
        self.tiers = by_threshold.into_values().collect();
        self
    }

    /// This price with the cache rates stated in `cache`, in the base rates and in
    /// every tier: a rate someone states is flat, not scaled by a tier.
    #[must_use]
    pub fn with_cache_rates(mut self, cache: CacheRates) -> Self {
        if cache.is_empty() {
            return self;
        }
        self.rates = cache.applied_to(self.rates);
        self.tiers = self
            .tiers
            .iter()
            .map(|tier| Tier {
                rates: cache.applied_to(tier.rates),
                ..*tier
            })
            .collect();
        self
    }

    /// The base rates, which a request no tier covers pays.
    #[must_use]
    pub fn rates(&self) -> Rates {
        self.rates
    }

    /// The tiers, ascending by threshold.
    #[must_use]
    pub fn tiers(&self) -> &[Tier] {
        &self.tiers
    }

    /// The rates a request with `input_tokens` of input pays: those of the highest
    /// tier its input is more than, or the base rates when it is more than none.
    #[must_use]
    pub fn rates_for(&self, input_tokens: u64) -> Rates {
        self.tiers
            .iter()
            .rev()
            .find(|tier| input_tokens > tier.over_input_tokens)
            .map_or(self.rates, |tier| tier.rates)
    }

    /// The base input rate in USD per million tokens.
    #[must_use]
    pub fn input_per_mtok(&self) -> f64 {
        self.rates.input_per_mtok()
    }

    /// The base output rate in USD per million tokens.
    #[must_use]
    pub fn output_per_mtok(&self) -> f64 {
        self.rates.output_per_mtok()
    }

    /// What `usage` costs, in trillionths of a dollar, so that adding costs up is exact.
    ///
    /// The request pays the rates of the tier its `input_tokens` falls in, output
    /// included. `cached_tokens` and `cache_write_tokens` are parts of `input_tokens`,
    /// not additions to it, so each is priced at its own rate and only the remainder at
    /// the input rate; a cache rate the price does not state is the input rate. `ttl` is
    /// how long the request asked for its cache writes to be kept.
    ///
    /// Saturates rather than wrapping: two `u64` token counts at two `u64` rates fit a
    /// `u128` apart, and only their sum could overflow it.
    #[must_use]
    pub fn cost_of(&self, usage: Usage, ttl: Option<CacheTtl>) -> u128 {
        self.parts_of(usage, ttl)
            .into_iter()
            .fold(0, u128::saturating_add)
    }

    /// What `usage` costs, by what it went on. An amount too large for its field is the
    /// largest one that fits.
    #[cfg(feature = "plugin")]
    #[must_use]
    pub fn spending_of(&self, usage: Usage, ttl: Option<CacheTtl>) -> crate::SpendingCost {
        let parts = self.parts_of(usage, ttl);
        let [_, reads, writes, _] = parts;
        let rate = self.rates_for(usage.input_tokens).input_micros_per_mtok;
        let (cached, written) = cached_and_written(usage);
        let plain = (u128::from(cached) + u128::from(written)) * u128::from(rate);
        let signed = |units: u128| i128::try_from(units).unwrap_or(i128::MAX);
        let saved = signed(plain).saturating_sub(signed(reads.saturating_add(writes)));
        let saved = i64::try_from(saved).unwrap_or(match saved < 0 {
            true => i64::MIN,
            false => i64::MAX,
        });
        let [input, reads, writes, output] =
            parts.map(|units| u64::try_from(units).unwrap_or(u64::MAX));
        crate::SpendingCost::new(input, reads, writes, output, saved)
    }

    /// The cost of the plain input, of what was read from the cache, of what was written
    /// into it, and of the output.
    fn parts_of(&self, usage: Usage, ttl: Option<CacheTtl>) -> [u128; 4] {
        let rates = self.rates_for(usage.input_tokens);
        let (cached, written) = cached_and_written(usage);
        let at = |tokens: u64, rate: u64| u128::from(tokens) * u128::from(rate);
        [
            at(
                usage.input_tokens - cached - written,
                rates.input_micros_per_mtok,
            ),
            at(cached, rates.cache_read_micros()),
            at(written, rates.cache_write_micros(ttl)),
            at(usage.output_tokens, rates.output_micros_per_mtok),
        ]
    }

    /// What `input_tokens` in and `output_tokens` out cost, in USD, every input
    /// token at the input rate of the tier the request falls in.
    #[must_use]
    pub fn cost_usd(&self, input_tokens: u64, output_tokens: u64) -> f64 {
        let rates = self.rates_for(input_tokens);
        // Each product is exact in `u128` (two `u64`s cannot overflow it); only the
        // sum could, so it is taken in `f64` after both are widened.
        let input = u128::from(input_tokens) * u128::from(rates.input_micros_per_mtok);
        let output = u128::from(output_tokens) * u128::from(rates.output_micros_per_mtok);
        (input as f64 + output as f64) / COST_DIVISOR
    }
}

/// What a reply with `usage` cost, in trillionths of a dollar: what the provider says
/// it charged, else what its tokens come to at `price`. `None` when neither is known.
/// `ttl` is how long its request asked for its cache writes to be kept.
#[must_use]
pub fn cost_of_reply(usage: Usage, ttl: Option<CacheTtl>, price: Option<&Pricing>) -> Option<u128> {
    const UNITS_PER_NANO_USD: u128 = 1_000;
    usage
        .charged_nano_usd
        .map(|charged| u128::from(charged) * UNITS_PER_NANO_USD)
        .or_else(|| price.map(|price| price.cost_of(usage, ttl)))
}

/// The input that was read from the cache and that was written into it.
///
/// They are parts of `input_tokens`, so a count past what is left of it is a provider's
/// bad number and is taken as all that is left.
fn cached_and_written(usage: Usage) -> (u64, u64) {
    let cached = usage.cached_tokens.unwrap_or(0).min(usage.input_tokens);
    let written = usage
        .cache_write_tokens
        .unwrap_or(0)
        .min(usage.input_tokens - cached);
    (cached, written)
}

fn usd(micros: u64) -> f64 {
    micros as f64 / MICROS_PER_USD
}

/// One rate in micro-USD, refusing what cannot be a price.
fn micros(rate: &'static str, usd: f64) -> Result<u64, PricingError> {
    if !usd.is_finite() {
        return Err(PricingError::NotFinite { rate });
    }
    if usd < 0.0 {
        return Err(PricingError::Negative { rate });
    }
    let micros = (usd * MICROS_PER_USD).round();
    // `u64::MAX as f64` rounds up to 2^64, which is itself out of range, so `>=`
    // is the exact edge; a plain `as u64` would saturate and accept it silently.
    if micros >= u64::MAX as f64 {
        return Err(PricingError::TooLarge { rate });
    }
    Ok(micros as u64)
}

/// Why a stated price was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PricingError {
    /// The rate is NaN or infinite.
    NotFinite {
        /// Which rate: `input`, `output`, `cache read`, or `cache write`.
        rate: &'static str,
    },
    /// The rate is below zero.
    Negative {
        /// Which rate: `input`, `output`, `cache read`, or `cache write`.
        rate: &'static str,
    },
    /// The rate does not fit in micro-USD held as a `u64`.
    TooLarge {
        /// Which rate: `input`, `output`, `cache read`, or `cache write`.
        rate: &'static str,
    },
}

impl PricingError {
    /// Which rate was refused: `input`, `output`, `cache read`, or `cache write`.
    #[must_use]
    pub fn rate(&self) -> &'static str {
        match self {
            Self::NotFinite { rate } | Self::Negative { rate } | Self::TooLarge { rate } => rate,
        }
    }
}

impl fmt::Display for PricingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite { rate } => write!(f, "the {rate} price is not a finite number"),
            Self::Negative { rate } => write!(f, "the {rate} price is negative"),
            Self::TooLarge { rate } => write!(f, "the {rate} price is too large to represent"),
        }
    }
}

impl std::error::Error for PricingError {}

/// What the models.dev catalog says models charge, by provider and model.
///
/// A provider can list a model the catalog gives no usable price for: it states
/// none, or one this build cannot read whole. That listing is kept, as `None`,
/// rather than dropped, because a price another provider lists for the same model
/// id is not what this one charges, and a rejected tier means the real price is
/// higher than a flat one would say.
///
/// It is shared rather than copied: the catalog lists thousands of models and every
/// plugin set a session builds is handed a table that holds it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PriceCatalog {
    providers: Arc<BTreeMap<String, BTreeMap<String, Option<Pricing>>>>,
    /// Each model id every provider that lists it agrees on the price of. Built once
    /// so a lookup under a provider name the catalog does not use is one map read:
    /// a usage report asks once per stored request, and scanning every provider for
    /// each took the better part of a second per 200,000 requests.
    agreed: Arc<BTreeMap<String, Pricing>>,
}

impl PriceCatalog {
    /// A catalog of these listings, by provider id and then model id. `None` is a
    /// model the provider lists but the catalog gives no usable price for.
    #[must_use]
    pub fn new(providers: BTreeMap<String, BTreeMap<String, Option<Pricing>>>) -> Self {
        // `None` marks a model id two providers disagree about, or one provider
        // lists without a usable price.
        let mut listed: BTreeMap<&str, Option<&Pricing>> = BTreeMap::new();
        for models in providers.values() {
            for (model, listing) in models {
                let slot = listed.entry(model).or_insert(listing.as_ref());
                if slot.is_some() && *slot != listing.as_ref() {
                    *slot = None;
                }
            }
        }
        let agreed = listed
            .into_iter()
            .filter_map(|(model, price)| Some((model.to_owned(), price?.clone())))
            .collect();
        Self {
            providers: Arc::new(providers),
            agreed: Arc::new(agreed),
        }
    }

    /// The price of `model` served by the provider named `provider`.
    ///
    /// A provider the catalog lists the model under is final: its price, or none
    /// when the catalog gave it no usable one, and never another provider's.
    ///
    /// The provider name is the config's own, so it matches the catalog's id only
    /// when the person named it the same. When it does not, a model id the catalog
    /// lists under providers that all agree on its price still answers; one they
    /// disagree about does not, because a wrong price is worse than none, and one
    /// any provider lists without a usable price does not either.
    #[must_use]
    pub fn get(&self, provider: &str, model: &str) -> Option<Pricing> {
        match self
            .providers
            .get(provider)
            .and_then(|models| models.get(model))
        {
            Some(listing) => listing.clone(),
            None => self.agreed.get(model).cloned(),
        }
    }

    /// Every price, as provider id, model id, and price; a listing with no usable
    /// price is not among them (see [`listings`](Self::listings)).
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str, &Pricing)> {
        self.listings()
            .filter_map(|(provider, model, price)| Some((provider, model, price?)))
    }

    /// Every listing, as provider id, model id, and its price, or `None` when the
    /// provider lists the model without a usable one.
    pub fn listings(&self) -> impl Iterator<Item = (&str, &str, Option<&Pricing>)> {
        self.providers.iter().flat_map(|(provider, models)| {
            models
                .iter()
                .map(move |(model, price)| (provider.as_str(), model.as_str(), price.as_ref()))
        })
    }

    /// Whether the catalog prices no model at all, which a catalog of listings
    /// without usable prices does not.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }
}

impl fmt::Debug for PriceCatalog {
    /// A count, not the catalog: it is thousands of models, and a failed assertion
    /// on a table that holds it should stay readable.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PriceCatalog")
            .field("models", &self.iter().count())
            .finish()
    }
}

/// What the config and the models.dev catalog say models charge, looked up by
/// provider and model.
///
/// A model's own price wins over the price stated for its provider, and a stated
/// price wins over the catalog's: a price anyone states, even `0`, replaces the
/// catalog's for that model entirely, cache rates and tiers included. A model with
/// none of the three is unpriced, and [`get`](Self::get) says so rather than
/// guessing zero.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PriceTable {
    providers: BTreeMap<String, Pricing>,
    models: BTreeMap<(String, String), Pricing>,
    provider_cache: BTreeMap<String, CacheRates>,
    model_cache: BTreeMap<(String, String), CacheRates>,
    catalog: PriceCatalog,
    /// What the catalog calls a provider that goes by another name here.
    catalog_names: BTreeMap<String, String>,
}

impl PriceTable {
    /// A table with no prices.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The price of every model of `provider` that has none of its own.
    #[must_use]
    pub fn with_provider(mut self, provider: impl Into<String>, pricing: Pricing) -> Self {
        self.providers.insert(provider.into(), pricing);
        self
    }

    /// The price of one model of `provider`.
    #[must_use]
    pub fn with_model(
        mut self,
        provider: impl Into<String>,
        model: impl Into<String>,
        pricing: Pricing,
    ) -> Self {
        self.models.insert((provider.into(), model.into()), pricing);
        self
    }

    /// The cache rates of every model of `provider` that states none of its own.
    ///
    /// They refine whatever price the model has, stated or from the catalog, and
    /// mean nothing for a model with no price.
    #[must_use]
    pub fn with_provider_cache(mut self, provider: impl Into<String>, cache: CacheRates) -> Self {
        self.provider_cache.insert(provider.into(), cache);
        self
    }

    /// The cache rates of one model of `provider`.
    #[must_use]
    pub fn with_model_cache(
        mut self,
        provider: impl Into<String>,
        model: impl Into<String>,
        cache: CacheRates,
    ) -> Self {
        self.model_cache
            .insert((provider.into(), model.into()), cache);
        self
    }

    /// The catalog's prices, for a model nothing else prices.
    #[must_use]
    pub fn with_catalog(mut self, catalog: PriceCatalog) -> Self {
        self.catalog = catalog;
        self
    }

    /// Look `provider` up in the catalog as `name`, for one that goes by another name
    /// there.
    #[must_use]
    pub fn with_catalog_name(
        mut self,
        provider: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        let (provider, name) = (provider.into(), name.into());
        if provider != name {
            self.catalog_names.insert(provider, name);
        }
        self
    }

    /// The price of `model` under `provider`: the model's own, else its provider's,
    /// else the catalog's, with the cache rates stated for the model, else for the
    /// provider, in place of that price's own.
    #[must_use]
    pub fn get(&self, provider: &str, model: &str) -> Option<Pricing> {
        let key = (provider.to_owned(), model.to_owned());
        let price = self
            .models
            .get(&key)
            .or_else(|| self.providers.get(provider))
            .cloned()
            .or_else(|| {
                let name = self.catalog_names.get(provider);
                self.catalog
                    .get(name.map_or(provider, String::as_str), model)
            })?;
        let cache = self
            .model_cache
            .get(&key)
            .copied()
            .unwrap_or_default()
            .or(self
                .provider_cache
                .get(provider)
                .copied()
                .unwrap_or_default());
        Some(price.with_cache_rates(cache))
    }

    /// Whether no price is stated or cataloged at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
            && self.models.is_empty()
            && self.provider_cache.is_empty()
            && self.model_cache.is_empty()
            && self.catalog.is_empty()
    }
}

#[cfg(test)]
mod tests;

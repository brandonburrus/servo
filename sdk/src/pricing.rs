//! Token prices, as the config states them and a plugin reads them.

use std::collections::BTreeMap;
use std::fmt;

const MICROS_PER_USD: f64 = 1_000_000.0;
/// `tokens * micros_per_mtok` is in micro-USD times a million tokens, so a cost in
/// USD divides by a million for each.
const COST_DIVISOR: f64 = 1.0e12;

/// What a model charges, in micro-USD per million tokens.
///
/// Fixed-point rather than `f64` so the table that carries it can be compared and
/// hashed like the rest of what the host hands a plugin ([`HostContext`] derives
/// `Eq`). A micro-USD per million tokens is a ten-thousandth of a cent per
/// billion tokens, far below any price a provider publishes.
///
/// [`HostContext`]: crate::HostContext
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pricing {
    /// Micro-USD charged per million input tokens.
    pub input_micros_per_mtok: u64,
    /// Micro-USD charged per million output tokens.
    pub output_micros_per_mtok: u64,
}

impl Pricing {
    /// Prices stated the way providers publish them: USD per million tokens.
    ///
    /// Each must be finite and not negative; `0` is valid and means free. A rate is
    /// rounded to the nearest micro-USD.
    pub fn per_mtok(input_usd: f64, output_usd: f64) -> Result<Self, PricingError> {
        Ok(Self {
            input_micros_per_mtok: micros("input", input_usd)?,
            output_micros_per_mtok: micros("output", output_usd)?,
        })
    }

    /// The input rate in USD per million tokens.
    #[must_use]
    pub fn input_per_mtok(&self) -> f64 {
        self.input_micros_per_mtok as f64 / MICROS_PER_USD
    }

    /// The output rate in USD per million tokens.
    #[must_use]
    pub fn output_per_mtok(&self) -> f64 {
        self.output_micros_per_mtok as f64 / MICROS_PER_USD
    }

    /// What `input_tokens` in and `output_tokens` out cost, in USD.
    #[must_use]
    pub fn cost_usd(&self, input_tokens: u64, output_tokens: u64) -> f64 {
        // Each product is exact in `u128` (two `u64`s cannot overflow it); only the
        // sum could, so it is taken in `f64` after both are widened.
        let input = u128::from(input_tokens) * u128::from(self.input_micros_per_mtok);
        let output = u128::from(output_tokens) * u128::from(self.output_micros_per_mtok);
        (input as f64 + output as f64) / COST_DIVISOR
    }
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
        /// Which rate: `input` or `output`.
        rate: &'static str,
    },
    /// The rate is below zero.
    Negative {
        /// Which rate: `input` or `output`.
        rate: &'static str,
    },
    /// The rate does not fit in micro-USD held as a `u64`.
    TooLarge {
        /// Which rate: `input` or `output`.
        rate: &'static str,
    },
}

impl PricingError {
    /// Which rate was refused: `input` or `output`.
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

/// The prices the config states, looked up by provider and model.
///
/// A model's own price wins over the price stated for its provider; a model with
/// neither is unpriced, and [`get`](Self::get) says so rather than guessing zero.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PriceTable {
    providers: BTreeMap<String, Pricing>,
    models: BTreeMap<(String, String), Pricing>,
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

    /// The price of `model` under `provider`, when the config states one.
    #[must_use]
    pub fn get(&self, provider: &str, model: &str) -> Option<Pricing> {
        self.models
            .get(&(provider.to_owned(), model.to_owned()))
            .or_else(|| self.providers.get(provider))
            .copied()
    }

    /// Whether no price is stated at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.providers.is_empty() && self.models.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_is_stored_as_micro_usd_and_read_back_as_usd() {
        let pricing = Pricing::per_mtok(1.25, 10.0).unwrap();
        assert_eq!(pricing.input_micros_per_mtok, 1_250_000);
        assert_eq!(pricing.output_micros_per_mtok, 10_000_000);
        assert_eq!(pricing.input_per_mtok(), 1.25);
        assert_eq!(pricing.output_per_mtok(), 10.0);
    }

    #[test]
    fn a_free_model_is_a_valid_price() {
        let pricing = Pricing::per_mtok(0.0, 0.0).unwrap();
        assert_eq!(pricing.input_micros_per_mtok, 0);
        assert_eq!(pricing.output_micros_per_mtok, 0);
        assert_eq!(pricing.cost_usd(5_000_000, 5_000_000), 0.0);
    }

    #[test]
    fn a_rate_is_rounded_to_the_nearest_micro_usd() {
        let pricing = Pricing::per_mtok(1.234_567_4, 1.234_567_6).unwrap();
        assert_eq!(pricing.input_micros_per_mtok, 1_234_567);
        assert_eq!(pricing.output_micros_per_mtok, 1_234_568);
    }

    #[test]
    fn a_negative_rate_is_refused_and_named() {
        assert_eq!(
            Pricing::per_mtok(-0.01, 1.0),
            Err(PricingError::Negative { rate: "input" })
        );
        assert_eq!(
            Pricing::per_mtok(1.0, -3.0),
            Err(PricingError::Negative { rate: "output" })
        );
    }

    #[test]
    fn a_rate_that_is_not_a_number_is_refused() {
        assert_eq!(
            Pricing::per_mtok(f64::NAN, 1.0),
            Err(PricingError::NotFinite { rate: "input" })
        );
        assert_eq!(
            Pricing::per_mtok(1.0, f64::INFINITY),
            Err(PricingError::NotFinite { rate: "output" })
        );
        assert_eq!(
            Pricing::per_mtok(f64::NEG_INFINITY, 1.0),
            Err(PricingError::NotFinite { rate: "input" })
        );
    }

    /// Negative zero is zero, not a negative price.
    #[test]
    fn negative_zero_is_free() {
        let pricing = Pricing::per_mtok(-0.0, 0.0).unwrap();
        assert_eq!(pricing.input_micros_per_mtok, 0);
    }

    #[test]
    fn a_rate_beyond_what_micro_usd_can_hold_is_refused() {
        assert_eq!(
            Pricing::per_mtok(1.0, 1.0e30),
            Err(PricingError::TooLarge { rate: "output" })
        );
        // The first value past `u64::MAX` micro-USD, which a saturating cast would
        // have silently accepted as the largest one.
        assert_eq!(
            Pricing::per_mtok(1.85e13, 1.0),
            Err(PricingError::TooLarge { rate: "input" })
        );
        assert!(Pricing::per_mtok(1.8e13, 1.0).is_ok());
    }

    #[test]
    fn a_pricing_error_names_the_rate_it_refused() {
        for error in [
            Pricing::per_mtok(f64::NAN, 1.0),
            Pricing::per_mtok(-1.0, 1.0),
            Pricing::per_mtok(1.0e30, 1.0),
        ] {
            assert_eq!(error.unwrap_err().rate(), "input");
        }
        assert_eq!(Pricing::per_mtok(1.0, -1.0).unwrap_err().rate(), "output");
    }

    #[test]
    fn a_pricing_error_reads_as_a_sentence_without_a_period() {
        assert_eq!(
            PricingError::Negative { rate: "input" }.to_string(),
            "the input price is negative"
        );
        assert_eq!(
            PricingError::NotFinite { rate: "output" }.to_string(),
            "the output price is not a finite number"
        );
        assert_eq!(
            PricingError::TooLarge { rate: "input" }.to_string(),
            "the input price is too large to represent"
        );
    }

    #[test]
    fn a_cost_is_the_tokens_times_each_rate() {
        let pricing = Pricing::per_mtok(1.25, 10.0).unwrap();
        let cost = pricing.cost_usd(2_000_000, 500_000);
        assert!((cost - 7.5).abs() < 1e-9, "2M in at 1.25 + 0.5M out at 10");
        assert_eq!(pricing.cost_usd(0, 0), 0.0);
    }

    #[test]
    fn a_cost_of_the_most_tokens_at_the_highest_rate_is_finite_not_wrapped() {
        let pricing = Pricing {
            input_micros_per_mtok: u64::MAX,
            output_micros_per_mtok: u64::MAX,
        };
        let cost = pricing.cost_usd(u64::MAX, u64::MAX);
        assert!(cost.is_finite());
        // 2 * (2^64)^2 / 1e12 is about 6.8e26; a wrapped product would be tiny.
        assert!(cost > 6.0e26, "{cost}");
    }

    #[test]
    fn a_models_own_price_wins_over_its_providers() {
        let provider = Pricing::per_mtok(3.0, 15.0).unwrap();
        let model = Pricing::per_mtok(1.0, 5.0).unwrap();
        let table = PriceTable::new()
            .with_provider("anthropic", provider)
            .with_model("anthropic", "haiku", model);
        assert_eq!(table.get("anthropic", "haiku"), Some(model));
        assert_eq!(table.get("anthropic", "sonnet"), Some(provider));
    }

    #[test]
    fn a_model_with_no_price_anywhere_is_unpriced() {
        let price = Pricing::per_mtok(1.0, 5.0).unwrap();
        let table = PriceTable::new()
            .with_provider("anthropic", price)
            .with_model("openai", "mini", price);
        assert_eq!(table.get("openai", "other"), None, "no provider price");
        assert_eq!(table.get("local", "mini"), None, "another provider's model");
        assert_eq!(
            table.get("anthropic", "mini"),
            Some(price),
            "falls to the provider, not to openai's model"
        );
    }

    #[test]
    fn an_empty_table_says_so_and_a_priced_one_does_not() {
        let price = Pricing::per_mtok(0.0, 0.0).unwrap();
        assert!(PriceTable::new().is_empty());
        assert!(!PriceTable::new().with_provider("local", price).is_empty());
        assert!(!PriceTable::new().with_model("local", "m", price).is_empty());
    }

    #[test]
    fn a_later_entry_for_the_same_key_replaces_the_earlier() {
        let first = Pricing::per_mtok(1.0, 1.0).unwrap();
        let second = Pricing::per_mtok(2.0, 2.0).unwrap();
        let table = PriceTable::new()
            .with_model("a", "m", first)
            .with_model("a", "m", second);
        assert_eq!(table.get("a", "m"), Some(second));
    }
}

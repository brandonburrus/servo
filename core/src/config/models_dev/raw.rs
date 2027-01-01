//! The catalog and its cache as written, read as a stream, because either is several
//! megabytes.
//!
//! A field that is not what Servo reads there counts as nothing said, so that one odd field
//! never costs the rest of the catalog.

use std::collections::BTreeMap;
use std::marker::PhantomData;

use serde::Deserialize;
use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{Pricing, Rates, Tier};

/// What a value can be read from. A kind of value that is not overridden here says nothing.
pub(super) trait Shape: Sized {
    fn number(_: f64) -> Option<Self> {
        None
    }

    fn integer(value: u64) -> Option<Self> {
        Self::number(value as f64)
    }

    fn text(_: &str) -> Option<Self> {
        None
    }

    fn list<'de, A: SeqAccess<'de>>(mut list: A) -> Result<Option<Self>, A::Error> {
        while list.next_element::<IgnoredAny>()?.is_some() {}
        Ok(None)
    }

    fn object<'de, A: MapAccess<'de>>(mut object: A) -> Result<Option<Self>, A::Error> {
        while object.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(None)
    }
}

/// A value of one shape, or nothing where the text holds any other.
pub(super) struct Lenient<T>(pub(super) Option<T>);

impl<T> Default for Lenient<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<'de, T: Shape> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct AnyValue<T>(PhantomData<T>);

        impl<'de, T: Shape> Visitor<'de> for AnyValue<T> {
            type Value = Option<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("any value")
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(match u64::try_from(value) {
                    Ok(value) => T::integer(value),
                    Err(_) => T::number(value as f64),
                })
            }

            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(T::integer(value))
            }

            fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
                Ok(T::number(value))
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(T::text(value))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, list: A) -> Result<Self::Value, A::Error> {
                T::list(list)
            }

            fn visit_map<A: MapAccess<'de>>(self, object: A) -> Result<Self::Value, A::Error> {
                T::object(object)
            }
        }

        deserializer
            .deserialize_any(AnyValue(PhantomData))
            .map(Self)
    }
}

impl Shape for f64 {
    fn number(value: f64) -> Option<Self> {
        Some(value)
    }
}

impl Shape for u64 {
    fn integer(value: u64) -> Option<Self> {
        Some(value)
    }
}

impl Shape for String {
    fn text(value: &str) -> Option<Self> {
        Some(value.to_owned())
    }
}

/// One item of another shape leaves nothing of the list, so that no tier goes missing unseen.
impl<T: Shape> Shape for Vec<T> {
    fn list<'de, A: SeqAccess<'de>>(mut list: A) -> Result<Option<Self>, A::Error> {
        let mut items = Some(Self::new());
        while let Some(Lenient(item)) = list.next_element()? {
            items = items.zip(item).map(|(mut items, item)| {
                items.push(item);
                items
            });
        }
        Ok(items)
    }
}

impl<T: Shape> Shape for BTreeMap<String, Lenient<T>> {
    fn object<'de, A: MapAccess<'de>>(object: A) -> Result<Option<Self>, A::Error> {
        Self::deserialize(MapAccessDeserializer::new(object)).map(Some)
    }
}

/// Read an object by the keys named here and pass over every other. Where a key is there
/// twice, the last one counts.
macro_rules! object {
    ($raw:ty { $($key:literal => $field:ident $(as $given:ident)?),+ $(,)? } $($also:ident)?) => {
        impl Shape for $raw {
            fn object<'de, A: MapAccess<'de>>(mut object: A) -> Result<Option<Self>, A::Error> {
                let mut raw = Self::default();
                while let Some(key) = object.next_key::<String>()? {
                    match key.as_str() {
                        $($key => {
                            let value = object.next_value()?;
                            raw.$field = $($given)?(value);
                        })+
                        $(_ if Self::$also(&key) => {
                            raw.said.insert(key, object.next_value()?);
                        })?
                        _ => drop(object.next_value::<IgnoredAny>()?),
                    }
                }
                Ok(Some(raw))
            }
        }
    };
}

#[derive(Default)]
pub(super) struct RawProvider {
    pub(super) models: Lenient<BTreeMap<String, Lenient<RawModel>>>,
    /// Its `name`, `api`, `env`, and `npm`, as the catalog wrote them.
    pub(super) said: Map<String, Value>,
}

impl RawProvider {
    fn is_said(key: &str) -> bool {
        matches!(key, "name" | "api" | "env" | "npm")
    }
}

object!(RawProvider { "models" => models } is_said);

#[derive(Default)]
pub(super) struct RawModel {
    pub(super) limit: Lenient<RawLimit>,
    pub(super) cost: Lenient<RawCost>,
    /// The keys [`ModelFacts`](super::ModelFacts) reads, kept as the catalog wrote them.
    pub(super) said: Map<String, Value>,
}

impl RawModel {
    fn is_said(key: &str) -> bool {
        matches!(
            key,
            "name"
                | "interleaved"
                | "tool_call"
                | "structured_output"
                | "modalities"
                | "reasoning_options"
                | "release_date"
                | "provider"
        )
    }
}

object!(RawModel { "limit" => limit, "cost" => cost } is_said);

#[derive(Default)]
pub(super) struct RawLimit {
    pub(super) context: Lenient<u64>,
    pub(super) output: Lenient<u64>,
}

object!(RawLimit { "context" => context, "output" => output });

/// What a model costs, in the catalog and in the cache alike.
#[derive(Default)]
pub(super) struct RawCost {
    input: Lenient<f64>,
    output: Lenient<f64>,
    cache_read: Option<Lenient<f64>>,
    cache_write: Option<Lenient<f64>>,
    tiers: Option<Lenient<Vec<RawTier>>>,
}

object!(RawCost {
    "input" => input,
    "output" => output,
    "cache_read" => cache_read as Some,
    "cache_write" => cache_write as Some,
    "tiers" => tiers as Some,
});

/// The rates of longer prompts. The catalog says which with `tier`, and the cache with `over`.
#[derive(Default)]
struct RawTier {
    tier: Option<Lenient<RawTierSpec>>,
    over: Lenient<u64>,
    input: Lenient<f64>,
    output: Lenient<f64>,
    cache_read: Option<Lenient<f64>>,
    cache_write: Option<Lenient<f64>>,
}

object!(RawTier {
    "tier" => tier as Some,
    "over" => over,
    "input" => input,
    "output" => output,
    "cache_read" => cache_read as Some,
    "cache_write" => cache_write as Some,
});

#[derive(Default)]
struct RawTierSpec {
    kind: Lenient<String>,
    size: Lenient<u64>,
}

object!(RawTierSpec { "type" => kind, "size" => size });

impl RawCost {
    /// The price it states. A malformed rate or tier makes the whole of it unusable, so that
    /// an unreadable tier cannot silently understate a price.
    pub(super) fn price(&self) -> Option<Pricing> {
        let tiers = match &self.tiers {
            None => Vec::new(),
            Some(tiers) => {
                let tiers = tiers.0.as_ref()?.iter().map(RawTier::price);
                tiers.collect::<Option<Vec<_>>>()?
            }
        };
        let rates = rates(
            &self.input,
            &self.output,
            self.cache_read.as_ref(),
            self.cache_write.as_ref(),
        )?;
        Some(Pricing::new(rates).with_tiers(tiers))
    }
}

impl RawTier {
    fn price(&self) -> Option<Tier> {
        let over = match &self.tier {
            Some(tier) => {
                let tier = tier.0.as_ref()?;
                tier.size
                    .0
                    .filter(|_| tier.kind.0.as_deref() == Some("context"))
            }
            None => self.over.0,
        };
        let rates = rates(
            &self.input,
            &self.output,
            self.cache_read.as_ref(),
            self.cache_write.as_ref(),
        )?;
        // One over nothing would be the price of every request.
        Some(Tier::new(over.filter(|over| *over > 0)?, rates))
    }
}

/// A rate that is there and cannot be read is not the same as one that is left out.
fn rates(
    input: &Lenient<f64>,
    output: &Lenient<f64>,
    cache_read: Option<&Lenient<f64>>,
    cache_write: Option<&Lenient<f64>>,
) -> Option<Rates> {
    let given = |rate: Option<&Lenient<f64>>| rate.map_or(Some(None), |rate| rate.0.map(Some));
    Rates::per_mtok(input.0?, output.0?, given(cache_read)?, given(cache_write)?).ok()
}

/// The cache file's root.
#[derive(Default)]
pub(super) struct RawCache {
    pub(super) fetched_at: Lenient<u64>,
    pub(super) attempted_at: Lenient<u64>,
    pub(super) attempted_version: Lenient<u64>,
    pub(super) windows: Value,
    pub(super) facts: Option<Value>,
    pub(super) facts_version: Lenient<u64>,
    pub(super) providers: Option<Value>,
    pub(super) prices: Lenient<BTreeMap<String, Lenient<SavedPrices>>>,
}

/// What each model of one provider costs. One that cannot be read is still listed, with no
/// price, so that its veto survives a round trip.
type SavedPrices = BTreeMap<String, Lenient<RawCost>>;

object!(RawCache {
    "fetched_at" => fetched_at,
    "attempted_at" => attempted_at,
    "attempted_version" => attempted_version,
    "facts_version" => facts_version,
    "windows" => windows,
    "facts" => facts as Some,
    "providers" => providers as Some,
    "prices" => prices,
});

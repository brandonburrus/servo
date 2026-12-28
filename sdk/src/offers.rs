//! The models a session could ask instead of its own, for a surface to choose from.
//!
//! What nobody states is left out rather than guessed: a window, a price, and the
//! effort levels a model takes are each absent when they are not known.

use serde::{Deserialize, Serialize};

/// The models of every provider the config names, as one session sees them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ModelOffers {
    /// The model the session asks now, as `provider/model`.
    pub current: String,
    /// The model new sessions start on, when one is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// About how many tokens the conversation holds, which another model reads again.
    pub conversation_tokens: u64,
    pub providers: Vec<ProviderOffers>,
    /// What the model is chosen for, such as `Reviewer`, when it is not to hold the
    /// conversation. It is then only chosen: no effort, and no default to save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

impl ModelOffers {
    /// What is offered to a session on `current`.
    #[must_use]
    pub fn new(current: impl Into<String>, providers: Vec<ProviderOffers>) -> Self {
        Self {
            current: current.into(),
            providers,
            ..Self::default()
        }
    }

    with_fields!(
        with_default => default: Option<String>,
        with_conversation_tokens => conversation_tokens: u64,
        with_role => role: Option<String>,
    );
}

/// One provider and what it offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProviderOffers {
    /// What the config calls it.
    pub name: String,
    /// What a person calls it, when something says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub state: OffersState,
    /// When it last listed its models, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listed_at: Option<u64>,
    /// Its models, newest first where that is known.
    pub models: Vec<OfferedModel>,
}

impl ProviderOffers {
    #[must_use]
    pub fn new(name: impl Into<String>, state: OffersState, models: Vec<OfferedModel>) -> Self {
        Self {
            name: name.into(),
            display_name: None,
            state,
            listed_at: None,
            models,
        }
    }

    with_fields!(
        with_display_name => display_name: Option<String>,
        with_listed_at => listed_at: Option<u64>,
    );

    /// Its display name, or without one what the config calls it.
    #[must_use]
    pub fn called(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }
}

/// Where a provider's models come from, or why it cannot be used now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "is", rename_all = "snake_case")]
#[non_exhaustive]
pub enum OffersState {
    /// The provider's own list.
    Listed,
    /// The public catalog, which can name a model this key cannot use.
    FromCatalog,
    /// Only what the config names.
    FromConfig,
    /// There is no key where the config says it is.
    KeyMissing {
        /// Where, such as `$OPENAI_API_KEY`.
        key: String,
    },
    /// The provider refused the key.
    KeyRefused { key: String },
    /// Nothing answers at its address on this machine.
    NotRunning { address: String },
    /// It could not be asked for another reason.
    Unreachable { why: String },
}

/// One model a session could ask.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OfferedModel {
    /// The id a request names it by, without the provider.
    pub id: String,
    /// What a person calls it, when something says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// The most tokens a conversation may hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<OfferedPrice>,
    /// The effort levels it takes. An empty list is a model that has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    /// The level it would be asked for: the one last used with it, or its default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// What it reads beside text, `image` and `pdf` among them, when that is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<String>>,
    /// Whether to show it before anything is searched for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub featured: bool,
    /// Why this session cannot use it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unusable: Option<Unusable>,
    /// Whether its provider lists it as a decision model, which holds no conversation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decides: bool,
}

impl OfferedModel {
    /// A model known only by its id.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Self::default()
        }
    }

    /// Its display name, or without one its id.
    #[must_use]
    pub fn called(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.id)
    }

    with_fields!(
        with_display_name => display_name: Option<String>,
        with_context_window => context_window: Option<u64>,
        with_price => price: Option<OfferedPrice>,
        with_efforts => efforts: Option<Vec<String>>,
        with_effort => effort: Option<String>,
        with_inputs => inputs: Option<Vec<String>>,
        with_featured => featured: bool,
        with_unusable => unusable: Option<Unusable>,
        with_decides => decides: bool,
    );
}

/// What a model costs, in millionths of a dollar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OfferedPrice {
    /// For a million tokens of input.
    pub input_micros: u64,
    /// For a million tokens of output.
    pub output_micros: u64,
    /// For reading the conversation as it stands once, with nothing of it cached.
    pub conversation_micros: u64,
}

impl OfferedPrice {
    #[must_use]
    pub const fn new(input_micros: u64, output_micros: u64, conversation_micros: u64) -> Self {
        Self {
            input_micros,
            output_micros,
            conversation_micros,
        }
    }
}

/// Why a session cannot use a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Unusable {
    /// It cannot call tools, and Servo does everything through one.
    NoTools,
    /// The conversation is longer than its window.
    WindowTooSmall,
}

/// The model a person chose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ModelPick {
    /// As `provider/model`.
    pub model: String,
    /// The effort level, or `None` for the model's own choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Whether new sessions start on it too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub save_default: bool,
}

impl ModelPick {
    #[must_use]
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            effort: None,
            save_default: false,
        }
    }

    with_fields!(
        with_effort => effort: Option<String>,
        with_save_default => save_default: bool,
    );
}

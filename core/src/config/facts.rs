//! What is known about a model that its config does not declare, settled from the
//! endpoint's own list, what the endpoint rejected when the owner had it probed, and
//! the models.dev catalog, in that order (ADR-0053).
//!
//! They can disagree, and which one to believe depends on what is asked, so each value has its own rule here. A declaration is not looked at: whoever reads
//! a value lets one win.

use std::collections::{BTreeMap, BTreeSet};

use servo_agent_plugin_sdk::{ListedModel, ReasoningEcho, ReasoningEffort};

use super::{
    Endpoint, FactSource, ModelCatalog, ModelListings, Part, ProviderConfig, Rejections,
    RequestParam,
};

/// The settled facts about one model, each with the source it came from. What
/// neither source states is unknown, which refuses nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnownFacts {
    /// The smaller of the windows the two state, because a request that is too
    /// long for either can fail.
    pub context_window: Option<(u64, FactSource)>,
    /// The smaller of the two output limits.
    pub max_output_tokens: Option<(u64, FactSource)>,
    /// The levels of the first source that says which the model takes. An empty
    /// list says that it takes none.
    pub efforts: Option<(Vec<ReasoningEffort>, FactSource)>,
    /// The levels a probe found rejected, which are out of `efforts`. The endpoint's
    /// own list is believed over a probe, so beside one this is empty.
    pub rejected_efforts: Vec<ReasoningEffort>,
    /// The request parameters a probe found rejected.
    pub rejected_params: BTreeSet<RequestParam>,
    /// The kinds of input that every source which lists kinds leaves out.
    pub refused_parts: BTreeMap<Part, FactSource>,
    /// Who says that the model can be held to a JSON schema.
    pub takes_schema: Option<FactSource>,
    /// Who says that it cannot. Both can be set: a run that needs a schema asks for
    /// one yes, and a configured one is refused by one no.
    pub refuses_schema: Option<FactSource>,
    /// Whether the model calls tools, which only the catalog states.
    pub tool_call: Option<bool>,
    /// The field the model's reasoning arrives in, which only the catalog states.
    pub reasoning_field: Option<ReasoningEcho>,
}

impl KnownFacts {
    /// Take what a probe found rejected out of what the catalog says. What the
    /// endpoint publishes stands.
    fn without(mut self, rejections: Rejections) -> Self {
        self.rejected_params = rejections
            .params
            .iter()
            .filter_map(|param| RequestParam::parse(param))
            .collect();
        if self.rejected_params.contains(&RequestParam::ResponseFormat)
            && self.takes_schema != Some(FactSource::Endpoint)
        {
            self.takes_schema = None;
            self.refuses_schema = self
                .refuses_schema
                .filter(|source| *source == FactSource::Endpoint)
                .or(Some(FactSource::Probe));
        }
        if matches!(self.efforts, Some((_, FactSource::Endpoint))) {
            return self;
        }
        if let Some((levels, source)) = &mut self.efforts
            && !levels.is_empty()
        {
            levels.retain(|level| !rejections.efforts.contains(level));
            if levels.is_empty() {
                *source = FactSource::Probe;
            }
        }
        self.rejected_efforts = rejections.efforts;
        self
    }

    /// Whether the model can be held to a JSON schema, and who says so. One yes is
    /// enough.
    #[must_use]
    pub fn structured_output(&self) -> Option<(bool, FactSource)> {
        self.takes_schema
            .map(|source| (true, source))
            .or_else(|| self.refuses_schema.map(|source| (false, source)))
    }
}

/// The facts about `model` of `provider`, given by its name and entry, served from
/// `endpoint`.
pub(super) fn known(
    catalog: &ModelCatalog,
    listings: &ModelListings,
    provider: (&str, &ProviderConfig),
    endpoint: Option<&Endpoint>,
    model: &str,
) -> KnownFacts {
    let rejections = endpoint
        .map(|endpoint| listings.rejections(endpoint, model))
        .unwrap_or_default();
    published(catalog, listings, provider, endpoint, model).without(rejections)
}

/// [`known`], leaving out what a probe found.
pub(crate) fn published(
    catalog: &ModelCatalog,
    listings: &ModelListings,
    provider: (&str, &ProviderConfig),
    endpoint: Option<&Endpoint>,
    model: &str,
) -> KnownFacts {
    let (name, entry) = provider;
    let provider = entry.catalog_name(name);
    let listing = endpoint.and_then(|endpoint| listings.read(&entry.list_endpoint(endpoint)));
    let listed = listing.as_ref().and_then(|listing| listing.model(model));
    let unlisted = ListedModel::default();
    let listed = listed.unwrap_or(&unlisted);
    let cataloged = catalog.facts(provider, model);

    let smaller = |listed: Option<u64>, cataloged: Option<u64>| {
        [
            listed.map(|value| (value, FactSource::Endpoint)),
            cataloged.map(|value| (value, FactSource::Catalog)),
        ]
        .into_iter()
        .flatten()
        .min()
    };
    let says = |answer: bool| {
        [
            (listed.structured_output, FactSource::Endpoint),
            (cataloged.structured_output, FactSource::Catalog),
        ]
        .into_iter()
        .find(|(said, _)| *said == Some(answer))
        .map(|(_, source)| source)
    };
    let refused_parts = [
        (Part::Image, listed.image_input, cataloged.image_input),
        (Part::Pdf, listed.pdf_input, cataloged.pdf_input),
        (Part::Audio, listed.audio_input, cataloged.audio_input),
    ]
    .into_iter()
    .filter_map(|(part, listed, cataloged)| match (listed, cataloged) {
        (Some(true), _) | (_, Some(true)) | (None, None) => None,
        (Some(false), _) => Some((part, FactSource::Endpoint)),
        (None, Some(false)) => Some((part, FactSource::Catalog)),
    })
    .collect();
    KnownFacts {
        context_window: smaller(
            listed.context_window,
            catalog.context_window(provider, model),
        ),
        max_output_tokens: smaller(listed.max_output_tokens, cataloged.max_output_tokens),
        efforts: listed
            .efforts
            .clone()
            .map(|efforts| (efforts, FactSource::Endpoint))
            .or_else(|| {
                cataloged
                    .efforts
                    .map(|efforts| (efforts, FactSource::Catalog))
            }),
        refused_parts,
        takes_schema: says(true),
        refuses_schema: says(false),
        tool_call: cataloged.tool_call,
        reasoning_field: cataloged.reasoning_field,
        rejected_efforts: Vec::new(),
        rejected_params: BTreeSet::new(),
    }
}

#[cfg(test)]
mod tests;

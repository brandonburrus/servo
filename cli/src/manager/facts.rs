//! What a run's own flags need to be known about its model, checked before anything is
//! stored or sent.

use std::time::SystemTime;

use servo_agent_sdk::OpenOptions;

use crate::app::Prepared;
use crate::args::Fail;
use crate::assemble::due_catalog;

/// Refuse a flag the model is not known to be able to keep.
pub(super) fn check(prepared: &Prepared, open: &OpenOptions) -> Result<(), Fail> {
    if open.output_schema.is_some() {
        structured_output(prepared)?;
    }
    Ok(())
}

/// Whether a flag needs a fact about the model that nothing states.
fn missing(prepared: &Prepared, open: &OpenOptions) -> bool {
    let config = &prepared.config;
    open.output_schema.is_some() && config.structured_output(&config.model).is_none()
}

/// `prepared`, or what `again` makes of it once the models.dev catalog has been
/// fetched, when a flag needs a fact from a catalog that is due to be. The first run on
/// a machine has none yet, and would otherwise be refused before it ever asked for one.
///
/// It blocks on the fetch, so it runs on a thread the runtime set aside for that.
pub(super) fn informed(
    prepared: Prepared,
    open: &OpenOptions,
    again: impl FnOnce() -> Result<Prepared, Fail>,
) -> Result<Prepared, Fail> {
    if !missing(&prepared, open) {
        return Ok(prepared);
    }
    let Some((url, path)) = due_catalog(&prepared, SystemTime::now()) else {
        return Ok(prepared);
    };
    let fetch = servo_agent_core::refresh_models_dev(&url, &path, SystemTime::now());
    match tokio::runtime::Handle::current().block_on(fetch) {
        Ok(()) => again(),
        // What is missing stays missing, and the check says so.
        Err(_) => Ok(prepared),
    }
}

fn structured_output(prepared: &Prepared) -> Result<(), Fail> {
    let model = &prepared.config.model;
    let why = match prepared.config.structured_output(model) {
        Some(true) => return Ok(()),
        Some(false) => "does not support structured output",
        None => "is not known to support structured output",
    };
    let (provider, id) = (&model.provider, &model.id);
    Err(Fail::new(
        format!("--output-schema cannot be used: {provider}/{id} {why}"),
        format!(
            "choose another model with -m, or, if its endpoint takes a JSON Schema, add \
             response_format to providers.{provider}.models.{id}.capabilities.request_params \
             beside the parameters it already lists"
        ),
    ))
}

#[cfg(test)]
mod tests;

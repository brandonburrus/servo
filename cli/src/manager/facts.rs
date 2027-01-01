//! What a run's own flags need to be known about its model, checked before anything is
//! stored or sent.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use servo_agent_plugin_sdk::{OpenOptions, SpendLimits};

use crate::app::Prepared;
use crate::args::Fail;
use crate::assemble::due_catalog;

/// How long the first session on a machine waits for the catalog.
pub(crate) const FIRST_CATALOG: Duration = Duration::from_secs(3);

/// Refuse a flag the model is not known to be able to keep.
pub(super) fn check(prepared: &Prepared, open: &OpenOptions) -> Result<(), Fail> {
    if let Some(schema) = &open.output_schema {
        structured_output(prepared)?;
        // It goes to the provider and into the log as it is: a redacted one would ask
        // for something else.
        if prepared
            .redaction
            .redact_json(&mut Value::Object(schema.clone()))
        {
            return Err(Fail::new(
                "--output-schema cannot be used: it has what looks like a secret",
                "take the secret out of the schema, then run it again",
            ));
        }
    }
    spending(prepared, open.limits)
}

/// Whether a flag needs a fact about the model that nothing states.
fn missing(prepared: &Prepared, open: &OpenOptions) -> bool {
    let config = &prepared.config;
    (open.output_schema.is_some() && config.structured_output(&config.model).is_none())
        || (open.limits.cost_micros.is_some() && !priced(prepared))
}

/// Whether anything says what the model charges.
fn priced(prepared: &Prepared) -> bool {
    let model = &prepared.config.model;
    let prices = prepared.config.price_table();
    prices.get(&model.provider, &model.id).is_some()
}

/// `prepared`, or what `again` makes of it once the models.dev catalog has been
/// fetched, when a flag needs a fact from a catalog that is due to be. The first run on
/// a machine has none yet, and would otherwise be refused before it ever asked for one.
///
/// An interactive session waits too, though not for long, when there is no catalog at all:
/// it would go without prices, windows, and effort levels until it ends, and ask a gateway
/// over the wrong API.
///
/// It blocks on the fetch, so it runs on a thread the runtime set aside for that.
pub(super) fn informed(
    prepared: Prepared,
    open: &OpenOptions,
    again: impl FnOnce() -> Result<Prepared, Fail>,
) -> Result<Prepared, Fail> {
    let limit = if missing(&prepared, open) {
        Duration::MAX
    } else if open.asks && prepared.config.catalog.is_empty() {
        FIRST_CATALOG
    } else {
        return Ok(prepared);
    };
    let Some((url, path)) = due_catalog(&prepared, SystemTime::now()) else {
        return Ok(prepared);
    };
    if tokio::runtime::Handle::current().block_on(fetched(url, path, limit)) {
        again()
    } else {
        // What is missing stays missing, and the check says so.
        Ok(prepared)
    }
}

/// Whether the catalog at `url` came to `path` within `limit`. One that takes longer goes
/// on by itself, for the next session.
pub(crate) async fn fetched(url: String, path: PathBuf, limit: Duration) -> bool {
    let fetch = tokio::spawn(async move {
        servo_agent_core::refresh_models_dev(&url, &path, SystemTime::now()).await
    });
    matches!(tokio::time::timeout(limit, fetch).await, Ok(Ok(Ok(()))))
}

/// Refuse limits nothing would keep.
fn spending(prepared: &Prepared, limits: SpendLimits) -> Result<(), Fail> {
    let flag = match limits {
        SpendLimits {
            requests: Some(_), ..
        } => "--max-requests",
        SpendLimits {
            tokens: Some(_), ..
        } => "--max-tokens",
        SpendLimits {
            cost_micros: Some(_),
            ..
        } => "--max-cost",
        _ => return Ok(()),
    };
    if prepared.plugins.spend_cap().is_none() {
        return Err(Fail::new(
            format!("{flag} cannot be used: the budgeting plugin keeps it, and it is disabled"),
            format!("enable the budgeting plugin, or run without {flag}"),
        ));
    }
    if limits.cost_micros.is_some() && !priced(prepared) {
        let model = &prepared.config.model;
        return Err(Fail::new(
            format!(
                "--max-cost cannot be used: {}/{} has no known price",
                model.provider, model.id
            ),
            "choose another model with -m, or set a price for this one, as \
             https://getservo.dev/reference/configuration/models/#pricing says",
        ));
    }
    Ok(())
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

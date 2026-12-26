//! `servo provider test`: what a provider says about its models, with no session.
//!
//! This is the only command that asks a provider for its list, and `--probe` the
//! only one that spends money to learn what a model rejects.

use std::collections::BTreeMap;

use servo_agent_core::{
    Config, ConfigOverride, ConfiguredProviders, FactSource, KeySource, ModelListing, Part,
    ProbeAnswer, ProbeOutcome, ProbeReport, ResolvedModel, model_list_is_public,
};
use servo_agent_sdk::{Error, ErrorKind, redacted_url};

use crate::app;
use crate::args::{Fail, ProviderArgs};
use crate::out::Out;
use crate::verbs::Verb;

pub(crate) fn run(
    args: ProviderArgs,
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    let prepared =
        app::prepare_with_policy(None, None, None, verb.needs.policy()?, &overrides.into())?;
    let config = &prepared.config;
    let name = args.name.as_str();
    if !config.providers.contains_key(name) {
        let known: Vec<&str> = config.providers.keys().map(String::as_str).collect();
        return Err(Fail::new(
            format!("provider {name} is not configured"),
            format!("the configured ones are {}", known.join(", ")),
        ));
    }
    // Chosen first, so a probe that cannot run says so before anything is asked.
    let probed = args.probe.then(|| probed_model(config, name)).transpose()?;
    let endpoint = config
        .provider_endpoint(name, &prepared.env)
        .map_err(app::fail_from)?;
    let providers = prepared.providers();
    let mut out = Out::stdout();
    crate::runtime(verb.needs)?.block_on(async {
        let listing = match providers.list_models(name).await {
            Ok(listing) => listing,
            Err(error) => return failed(name, &endpoint.key, error),
        };
        out.line(said_of_list(name, &endpoint.base_url, &listing))?;
        for model in named_models(config, name) {
            out.text(format!("\n{}", facts(config, &model, &listing)))?;
        }
        match probed {
            Some(model) => probe(&providers, &model, &endpoint.key, &mut out).await,
            None => Ok(0),
        }
    })
}

/// Print why the provider could not be asked. A failure of the endpoint exits 1,
/// because the command line was right, and anything else is a usage error.
fn failed(name: &str, key: &KeySource, error: Error) -> Result<u8, Fail> {
    let base_url = format!("providers.{name}.base_url");
    let hint = match &error {
        Error::Secret { problem, hint } => return Err(Fail::new(problem, hint)),
        Error::Invalid(problem) => {
            return Err(Fail::new(
                problem,
                format!("check providers.{name} in the config"),
            ));
        }
        _ if error
            .error_kind()
            .is_some_and(|kind| kind.as_str() == ErrorKind::INVALID_KEY) =>
        {
            match key {
                KeySource::Env(variable) => format!("check the key in ${variable}"),
                KeySource::Secret(secret) => {
                    format!("store a new key with servo secret set {secret}")
                }
            }
        }
        Error::Connect(_) | Error::Timeout(_) => {
            format!("check the network, and {base_url} in the config")
        }
        Error::Status {
            status: 429 | 500..,
            ..
        } => "try again later".to_owned(),
        Error::Status { .. } => {
            format!("check the base_url, api, and headers of providers.{name} in the config")
        }
        _ => format!("check {base_url} in the config"),
    };
    Fail::new(format!("{name} could not be asked: {error}"), hint).print();
    Ok(1)
}

fn said_of_list(name: &str, base_url: &str, listing: &ModelListing) -> String {
    let shown = redacted_url(base_url);
    let Some(models) = listing.models() else {
        return format!(
            "{name} has no list of models at {shown}, so neither the address nor the key was \
             checked."
        );
    };
    let noun = if models.len() == 1 { "model" } else { "models" };
    let unchecked = if model_list_is_public(base_url) {
        " It lists them to anyone, so the key was not checked."
    } else {
        ""
    };
    format!(
        "{name} lists {} {noun} at {shown}.{unchecked}",
        models.len()
    )
}

/// The models the config names for `provider`: the default one first when it is
/// served there, then the others.
fn named_models(config: &Config, provider: &str) -> Vec<ResolvedModel> {
    let configured = config
        .providers
        .get(provider)
        .into_iter()
        .flat_map(|provider| provider.models.keys());
    let default = Some(&config.model)
        .filter(|model| model.provider == provider)
        .map(|model| &model.id);
    let mut models: Vec<ResolvedModel> = Vec::new();
    for id in default.into_iter().chain(configured) {
        if !models.iter().any(|model| model.id == *id) {
            models.push(ResolvedModel {
                provider: provider.to_owned(),
                id: id.clone(),
            });
        }
    }
    models
}

/// The one model a probe asks about.
fn probed_model(config: &Config, provider: &str) -> Result<ResolvedModel, Fail> {
    let mut models = named_models(config, provider);
    if config.model.provider == provider || models.len() == 1 {
        return Ok(models.swap_remove(0));
    }
    Err(Fail::new(
        format!(
            "--probe asks about one model, and the config names {} for {provider}",
            if models.is_empty() {
                "none".to_owned()
            } else {
                models.len().to_string()
            }
        ),
        format!(
            "name one with servo -c model.default={provider}/<model> provider test {provider} \
             --probe"
        ),
    ))
}

/// What is known about `model`, one value to a line, each with who says so.
fn facts(config: &Config, model: &ResolvedModel, listing: &ModelListing) -> String {
    let profile = config.reasoning_profile(model);
    let from = |source: Option<FactSource>| {
        source.map_or_else(String::new, |source| format!(", from {source}"))
    };
    let window = match profile.context_window {
        Some(window) => format!("{window} tokens{}", from(profile.context_window_source)),
        None => "not known".to_owned(),
    };
    let levels: Vec<&str> = profile
        .supported
        .iter()
        .map(servo_agent_sdk::ReasoningEffort::as_str)
        .collect();
    let mut levels = match (levels.is_empty(), profile.efforts_source) {
        (_, None) => "not known, so any is sent".to_owned(),
        (true, source) => format!("none{}", from(source)),
        (false, source) => format!("{}{}", levels.join(", "), from(source)),
    };
    if !profile.rejected_efforts.is_empty() {
        let rejected: Vec<&str> = profile
            .rejected_efforts
            .iter()
            .map(servo_agent_sdk::ReasoningEffort::as_str)
            .collect();
        levels.push_str(&format!(
            "; {} rejected, from {}",
            rejected.join(", "),
            FactSource::Probe
        ));
    }
    let mut inputs = vec![Part::Text.as_str()];
    let mut refused: BTreeMap<FactSource, Vec<&str>> = BTreeMap::new();
    for part in [Part::Image, Part::Pdf, Part::Audio] {
        if profile.accepts(part) {
            inputs.push(part.as_str());
        } else {
            let source = profile.refused_parts.get(&part).copied();
            refused
                .entry(source.unwrap_or(FactSource::Declared))
                .or_default()
                .push(part.as_str());
        }
    }
    let refused: String = refused
        .into_iter()
        .map(|(source, parts)| format!("; no {}, from {source}", parts.join(" or ")))
        .collect();
    let schema = match config.structured_output_source(model) {
        Some((takes, source)) => {
            format!("{}, from {source}", if takes { "yes" } else { "no" })
        }
        None => "not known".to_owned(),
    };
    let missing = match listing.models() {
        Some(_) if listing.model(&model.id).is_none() => " (not in the list)",
        _ => "",
    };
    format!(
        "{}/{}{missing}\n  \
         context window     {window}\n  \
         effort levels      {levels}\n  \
         input sent         {}{refused}\n  \
         structured output  {schema}\n",
        model.provider,
        model.id,
        inputs.join(", "),
    )
}

/// Send the paid requests, after saying how many.
async fn probe(
    providers: &ConfiguredProviders,
    model: &ResolvedModel,
    key: &KeySource,
    out: &mut Out,
) -> Result<u8, Fail> {
    let named = format!("{}/{}", model.provider, model.id);
    let probe = match providers.probe(model).await {
        Ok(probe) => probe,
        Err(error) => return failed(&model.provider, key, error),
    };
    if probe.requests() == 0 {
        out.line(format!(
            "\nThere is nothing to ask {named}: your config or the provider's list already \
             says what it takes."
        ))?;
        return Ok(0);
    }
    out.line(format!(
        "\nSending up to {} requests to {named}, each for at most {} tokens of output. The \
         provider bills them.",
        probe.requests(),
        probe.output_limit()
    ))?;
    let report = match probe.run().await {
        Ok(report) => report,
        Err(error) => return failed(&model.provider, key, error),
    };
    out.text(said_of_probe(&report))?;
    match report.stopped {
        Some(error) => failed(&model.provider, key, error),
        None => Ok(0),
    }
}

fn said_of_probe(report: &ProbeReport) -> String {
    let mut text = String::new();
    let mut rejected = 0;
    for ProbeAnswer { subject, outcome } in &report.answers {
        let outcome = match outcome {
            ProbeOutcome::Accepted => "accepted".to_owned(),
            ProbeOutcome::Rejected(why) => {
                rejected += 1;
                format!("rejected: {}", one_line(why))
            }
            ProbeOutcome::Unclear(why) => {
                format!(
                    "failed for a reason that does not name it: {}",
                    one_line(why)
                )
            }
        };
        text.push_str(&format!("  {:<20} {outcome}\n", subject.to_string()));
    }
    if report.answers.is_empty() {
        return text;
    }
    text.push_str(if rejected > 0 {
        "What was rejected is kept, and Servo refuses it from now on. "
    } else {
        "Nothing was rejected, so nothing is kept. "
    });
    text.push_str("What was accepted may still be ignored by the provider.\n");
    text
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;

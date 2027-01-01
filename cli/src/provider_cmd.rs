//! `servo provider`: set providers up from a script, and test what one says about its
//! models, with no session.
//!
//! `test --probe` is the only one that spends money. None prints a key, and none takes
//! one as an argument, where another process could read it.

use std::collections::BTreeMap;

use servo_agent_core::{
    Config, ConfigOverride, ConfiguredProviders, FactSource, KeySource, KeyVerdict, LoadedConfig,
    ModelListing, NewProvider, Part, Preset, ProbeAnswer, ProbeOutcome, ProbeReport, ProviderCheck,
    ResolvedModel, model_list_is_public,
};
use servo_agent_plugin_sdk::{Error, redacted_url};

use crate::args::{Fail, ProviderAddArgs, ProviderArgs, ProviderKey};
use crate::out::Out;
use crate::providers::{Added, Adding};
use crate::table::{Gives, column};
use crate::verbs::Verb;
use crate::waits::Waits;
use crate::{app, providers, style};

pub(crate) fn run(
    args: ProviderArgs,
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    match args {
        ProviderArgs::Test { name, probe } => test(&name, probe, verb, overrides),
        ProviderArgs::Add(add) => run_add(add, verb, overrides),
        ProviderArgs::Ls => ls(verb, overrides),
        ProviderArgs::Show { name } => show(&name, verb, overrides),
        ProviderArgs::Rm { name } => rm(&name, verb, overrides),
    }
}

/// `servo provider add`: everything it needs is on the command line or in the
/// environment, and nothing is written unless the provider answers.
fn run_add(args: ProviderAddArgs, verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let sources = app::sources_for(verb.needs, overrides)?;
    let mut provider = providers::identify(&args.provider)?;
    if let Some(name) = args.name {
        provider.name = name;
    } else if provider.preset.is_none() {
        return Err(Fail::new(
            "a provider added by its URL needs a name",
            "give one with --name; models are then written as <name>/<model>",
        ));
    }
    if provider.preset.is_none() && args.api.is_none() {
        return Err(Fail::new(
            "a provider added by its URL needs the API it speaks",
            "give it with --api, such as --api chat_completions",
        ));
    }
    provider.api = args.api;
    provider.model = args.model;
    provider.default = args.default;
    if args.reviewer && provider.model.is_none() {
        // Where every model is one for this, the newest is meant.
        let only = provider.preset.filter(|preset| preset.only_decides());
        let newest = only.and_then(Preset::newest_jev).ok_or_else(|| {
            Fail::new(
                "--reviewer needs the model that reviews commands",
                "name it with --model",
            )
        })?;
        provider.model = Some(newest.to_owned());
    }
    provider.reviewer = provider.model.clone().filter(|_| args.reviewer);
    let (_, plugins) = app::load(verb, &sources)?;
    providers::refuse(&sources, &plugins, &provider)?;
    let mut key = None;
    let mut out = Out::stdout();
    match args.key {
        ProviderKey::Env(variable) => provider.api_key_env = Some(variable),
        ProviderKey::Stdin => {
            // Looked for first, so that nobody types a key that cannot be kept.
            crate::secrets::store_of(&plugins)?;
            key = Some(crate::secrets::read_secret(&format!(
                "provider/{}",
                provider.name
            ))?);
        }
        ProviderKey::Found => provider.api_key_env = found_key(&provider, &sources.env)?,
    }
    let adding = Adding { provider, key };
    let endpoint = adding.provider.endpoint()?;
    let name = &adding.provider.name;
    let check = if args.no_check {
        None
    } else {
        let _waits = Waits::say(crate::plugins::statuses(&plugins));
        let asked =
            crate::runtime(verb.needs)?.block_on(providers::check(&sources, &plugins, &adding));
        match asked {
            Ok(check) => Some(check),
            Err(error) => {
                providers::unanswered(name, &endpoint.key, false, &error)?
                    .hint_more("; nothing was written")
                    .print();
                return Ok(1);
            }
        }
    };
    let listing = check.as_ref().map(|check| &check.listing);
    let added = providers::add(&sources, &plugins, &adding, listing)?;
    out.text(style::stdout(said_of_add(&adding, &added, check.as_ref())))?;
    Ok(0)
}

/// The variable to read the key from when the command line names none.
fn found_key(
    provider: &NewProvider,
    env: &BTreeMap<String, String>,
) -> Result<Option<String>, Fail> {
    if provider.preset.is_some_and(|preset| !preset.needs_key()) {
        return Ok(None);
    }
    let how = "name the variable that holds it with --key-env, or pass the key on stdin with \
               --key-stdin";
    let name = &provider.name;
    match providers::variables_set(provider.preset, env).as_slice() {
        [only] => Ok(Some((*only).to_owned())),
        [] => {
            let usual = provider
                .preset
                .map(|preset| format!(", and {} is not set", preset.key_env.join(" or ")))
                .unwrap_or_default();
            Err(Fail::new(format!("{name} needs a key{usual}"), how))
        }
        several => Err(Fail::new(
            format!(
                "{} are both set, and only one is used",
                several.join(" and ")
            ),
            "choose one with --key-env",
        )),
    }
}

/// Who is sent the commands that `model` reviews.
fn sent_to(provider: &NewProvider, model: &str) -> String {
    let (own, decides) = (
        provider.base_url.as_deref(),
        providers::decides(provider, model),
    );
    match providers::reviewers::receives_at(provider.preset, own, model, decides).as_slice() {
        [] => "They stay on this computer\n".to_owned(),
        [first, then @ ..] => {
            let then = match then {
                [] => String::new(),
                then => format!(", which passes them on to {}", then.join(" and ")),
            };
            format!(
                "Each command it reviews goes to {first}{then}, with what you typed, facts \
                 about the project, and the earlier commands. Known secrets are removed\n"
            )
        }
    }
}

fn said_of_add(adding: &Adding, added: &Added, check: Option<&ProviderCheck>) -> String {
    let provider = &adding.provider;
    let name = &provider.name;
    let by_maker = provider.preset.is_some_and(|preset| preset.by_maker) && provider.api.is_none();
    let mut text = if by_maker {
        format!(
            "Added {name}, asked over the API of each model's maker, in {}\n",
            added.path
        )
    } else {
        format!(
            "Added {name}, asked over {} at {}, in {}\n",
            added.endpoint.api,
            redacted_url(&added.endpoint.base_url),
            added.path
        )
    };
    text.push_str(&match &added.endpoint.key {
        KeySource::Unneeded => String::new(),
        KeySource::Env(variable) => format!("Its key is read from ${variable}\n"),
        KeySource::Secret(secret) => format!("Its key is in the keychain as {secret}\n"),
    });
    if let Some(check) = check {
        let listed = match check.listing.models() {
            Some([_]) => "It lists 1 model".to_owned(),
            Some(models) => format!("It lists {} models", models.len()),
            None => "It has no list of models".to_owned(),
        };
        text.push_str(&listed);
        text.push_str(match check.key {
            KeyVerdict::Accepted => " and takes the key\n",
            KeyVerdict::NoCredit => " and takes the key, but the account has no credit left\n",
            KeyVerdict::NotChecked => {
                ". It has no free way to check a key, so it was not checked\n"
            }
            KeyVerdict::Unneeded => "\n",
        });
    } else {
        text.push_str("Neither the address nor the key was checked\n");
    }
    let named = provider.model.as_deref();
    let decides = |model| providers::decides(provider, model);
    text.push_str(&match named {
        Some(model) if provider.reviewer.is_some() => {
            let mut said = format!("{name}/{model} reviews your commands in auto mode\n");
            said.push_str(&sent_to(provider, model));
            if provider.default {
                said.push_str(&format!("New sessions start on {name}/{model}\n"));
            }
            said
        }
        Some(model) if decides(model) => {
            format!("Have it review commands by setting model.permissions to {name}/{model}\n")
        }
        None if decides("") => {
            format!("Have it review commands by setting model.permissions to {name}/<model>\n")
        }
        Some(model) if provider.default => format!("New sessions start on {name}/{model}\n"),
        Some(model) => format!("Use it with servo --model {name}/{model}\n"),
        None => format!("Use it with servo --model {name}/<model>\n"),
    });
    if let (Some(model), Some(listing)) = (named, check.map(|check| &check.listing))
        && listing.models().is_some()
        && listing.model(model).is_none()
    {
        text.push_str(&format!(
            "{model} is not in its list, so check the spelling\n"
        ));
    }
    text
}

/// `servo provider ls`.
fn ls(verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let sources = app::sources_for(verb.needs, overrides)?;
    let (setup, plugins) = app::load(verb, &sources)?;
    let runtime = &setup.runtime;
    let stored = providers::stored_names(&plugins);
    let default = runtime.default_model().map(|model| &model.provider);
    let rows: Vec<Vec<String>> = runtime
        .named_providers()
        .filter_map(|name| Some((name, runtime.provider_config(name)?)))
        .map(|(name, provider)| {
            let key =
                providers::key_state(&provider.key_source(name), &sources.env, stored.as_deref());
            let mut key_text = key.source;
            if !key.state.is_empty() {
                key_text.push_str(&format!(" ({})", key.state));
            }
            vec![
                name.to_owned(),
                providers::api_text(provider),
                key_text,
                match default {
                    Some(default) if default == name => "default".to_owned(),
                    _ => String::new(),
                },
            ]
        })
        .collect();
    let mut out = Out::stdout();
    if rows.is_empty() {
        out.line("No provider is set up. Add one with servo provider add <preset|url>")?;
        return Ok(0);
    }
    let headers = vec![
        column("NAME", Gives::Nothing),
        column("API", Gives::Wraps),
        column("KEY", Gives::Wraps),
        column("", Gives::Nothing),
    ];
    out.text(crate::table::render(headers, rows))?;
    Ok(0)
}

/// `servo provider show`: what the config says of one, with no key and no login.
fn show(name: &str, verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let sources = app::sources_for(verb.needs, overrides)?;
    let (setup, plugins) = app::load(verb, &sources)?;
    let provider = setup
        .runtime
        .provider_config(name)
        .ok_or_else(|| unknown(name, setup.runtime.named_providers()))?;
    // What `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` put in place of the config's own,
    // which is where a request goes, unless `-c` set the same key.
    let env_of = |variable: &str, fields: &[&str]| {
        let pinned = fields.iter().any(|field| {
            overrides
                .iter()
                .any(|given| given.key == ["providers", name, field])
        });
        sources
            .env
            .get(variable)
            .filter(|value| !value.is_empty())
            .filter(|_| !pinned && setup.runtime.env_provider() == Some(name))
    };
    let env_url = env_of("SERVO_BASE_URL", &["base_url"]);
    let env_key = env_of("SERVO_API_KEY_ENV", &["api_key_env", "api_key_secret"]);
    let key_source = env_key.map_or_else(
        || provider.key_source(name),
        |variable| KeySource::Env(variable.clone()),
    );
    let key = providers::key_state(
        &key_source,
        &sources.env,
        providers::stored_names(&plugins).as_deref(),
    );
    let mut rows = vec![("api", provider.api.clone())];
    if let Some(preset) = provider.preset {
        rows.insert(0, ("preset", format!("{} ({})", preset.name, preset.title)));
        if preset.by_maker && !provider.api_stated {
            rows[1].1 = "that of each model's maker".to_owned();
        }
    }
    rows.extend(
        provider
            .api_by_model
            .iter()
            .map(|(glob, api)| ("api by model", format!("{glob} uses {api}"))),
    );
    match env_url {
        Some(url) => rows.push((
            "address",
            format!("{}, from $SERVO_BASE_URL", redacted_url(url)),
        )),
        None => {
            rows.extend(
                provider
                    .base_url
                    .iter()
                    .map(|url| ("address", redacted_url(url))),
            );
            rows.extend(
                provider.base_url_by_api.iter().map(|(api, url)| {
                    ("address by api", format!("{api} at {}", redacted_url(url)))
                }),
            );
        }
    }
    let shown = match key.state {
        "" => key.source,
        state => format!("{} ({state})", key.source),
    };
    rows.push((
        "key",
        match env_key {
            Some(_) => format!("{shown}, from $SERVO_API_KEY_ENV"),
            None => shown,
        },
    ));
    rows.push((
        "caching",
        provider.caching.map_or_else(
            || "chosen by the api and model".to_owned(),
            |mode| mode.as_str().to_owned(),
        ),
    ));
    let default = setup
        .runtime
        .default_model()
        .filter(|model| model.provider == name);
    rows.extend(default.map(|model| ("default model", model.id.clone())));
    if !provider.models.is_empty() {
        let models: Vec<&str> = provider.models.keys().map(String::as_str).collect();
        rows.push(("models set up", models.join(", ")));
    }
    let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
    let mut text = format!("{}\n", crate::table::printable(name));
    let mut last = "";
    for (label, value) in rows {
        let shown = if label == last { "" } else { label };
        let value = crate::table::hanging(width + 4, &crate::table::printable(&value));
        text.push_str(&format!("  {shown:<width$}  {value}\n"));
        last = label;
    }
    Out::stdout().text(text)?;
    Ok(0)
}

/// `servo provider rm`.
fn rm(name: &str, verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let sources = app::sources_for(verb.needs, overrides)?;
    let (setup, plugins) = app::load(verb, &sources)?;
    let removed = providers::remove(&sources, &setup.runtime, &plugins, name)?;
    let mut text = format!("Removed {name} from {}\n", removed.path);
    if let Some(secret) = removed.secret {
        text.push_str(&format!("Removed its key {secret} from the keychain\n"));
    }
    Out::stdout().text(style::stdout(text))?;
    Ok(0)
}

pub(crate) fn unknown<'n>(name: &str, known: impl Iterator<Item = &'n str>) -> Fail {
    let known: Vec<&str> = known.collect();
    Fail::new(
        format!("provider {name} is not configured"),
        if known.is_empty() {
            "add one with servo provider add".to_owned()
        } else {
            format!("the configured ones are {}", known.join(", "))
        },
    )
}

/// `servo provider test`.
fn test(name: &str, paid: bool, verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let given = overrides.into();
    let prepared = prepared_for(
        &app::read_at(None, verb.needs.policy()?, &given)?,
        &given,
        name,
    )?;
    let config = &prepared.config;
    // Chosen first, so a probe that cannot run says so before anything is asked.
    let probed = paid.then(|| probed_model(config, name)).transpose()?;
    let endpoint = config
        .provider_endpoint(name, &prepared.env)
        .map_err(app::fail_from)?;
    let asked = prepared.providers();
    let mut out = Out::stdout();
    crate::runtime(verb.needs)?.block_on(async {
        let listing = match asked.list_models(name).await {
            Ok(listing) => listing,
            Err(error) => return failed(name, &endpoint.key, error),
        };
        out.line(said_of_list(name, &endpoint.base_url, &listing))?;
        for model in named_models(config, name) {
            out.text(format!("\n{}", facts(config, &model, &listing)))?;
        }
        match probed {
            Some(model) => probe(&asked, &model, &endpoint.key, &mut out).await,
            None => Ok(0),
        }
    })
}

/// The model that stands in for a default when none is chosen. No session asks it.
pub(crate) const NO_MODEL: &str = "no-model-chosen";

/// What it takes to ask the provider called `name`, which needs no default model.
pub(crate) fn prepared_for(
    loaded: &LoadedConfig,
    given: &app::Given,
    name: &str,
) -> Result<app::Prepared, Fail> {
    let runtime = loaded.prompt_setup().runtime;
    // One that only the environment sets up has no entry.
    if runtime.default_model().is_some() {
        let prepared = app::prepare_from(loaded, given, None, None, None)?;
        let known = &prepared.config.providers;
        if !known.contains_key(name) {
            return Err(unknown(name, known.keys().map(String::as_str)));
        }
        return Ok(prepared);
    }
    if runtime.provider_config(name).is_none() {
        return Err(unknown(name, runtime.named_providers()));
    }
    let model = format!("{name}/{NO_MODEL}");
    app::prepare_from(loaded, given, Some(&model), None, None)
}

/// Print why the provider could not be asked. A failure of the endpoint exits 1,
/// because the command line was right, and anything else is a usage error.
fn failed(name: &str, key: &KeySource, error: Error) -> Result<u8, Fail> {
    providers::unanswered(name, key, true, &error)?.print();
    Ok(1)
}

pub(crate) fn said_of_list(name: &str, base_url: &str, listing: &ModelListing) -> String {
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
pub(crate) fn named_models(config: &Config, provider: &str) -> Vec<ResolvedModel> {
    let configured = config
        .providers
        .get(provider)
        .into_iter()
        .flat_map(|provider| provider.models.keys());
    let default = default_at(config, provider).map(|model| &model.id);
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

/// The default model, when one is chosen and `provider` serves it.
fn default_at<'c>(config: &'c Config, provider: &str) -> Option<&'c ResolvedModel> {
    Some(&config.model).filter(|model| model.provider == provider && model.id != NO_MODEL)
}

/// The one model a probe asks about.
fn probed_model(config: &Config, provider: &str) -> Result<ResolvedModel, Fail> {
    let mut models = named_models(config, provider);
    if default_at(config, provider).is_some() || models.len() == 1 {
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
pub(crate) fn facts(config: &Config, model: &ResolvedModel, listing: &ModelListing) -> String {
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
        .map(servo_agent_plugin_sdk::ReasoningEffort::as_str)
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
            .map(servo_agent_plugin_sdk::ReasoningEffort::as_str)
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
    if let Some(why) = &report.unkept {
        crate::style::say(crate::style::stderr(format_args!(
            "warning: what the probe used could not be kept, so servo usage leaves it out: {why}"
        )));
    }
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

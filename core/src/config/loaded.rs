//! One read of the config layers, and the views taken from it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use serde_json::Value;
use servo_agent_sdk::{ConfigScope, PermissionMode, SiteRule};

use crate::packages::PackagesConfig;
use crate::shell::applied_timeout;

use super::env::{Variable, describes_a_provider as env_provides};
use super::extract::{self, Settings};
use super::facts;
use super::files::{self, FileStamp, KeyPath, Origins};
use super::{
    AppConfig, Backups, CHOSEN_BY_SERVO, Config, ConfigError, Endpoint, KeySource, Layers,
    ModelCatalog, ModelListings, ModelRoles, OwnerExtraBody, PermissionsConfig, Preset, Problems,
    ProjectTrustGate, PromptSetup, ProviderConfig, ResolvedModel, ReviewerModel, RuntimeSelection,
    SYSTEMONE_API, SandboxSetup, SessionConfig, Sources, StorageConfig, TuiConfig, UpdateConfig,
    catalog_cache, env_model, from_override, model, overridden_keys, price_table, read_catalog,
    read_layers, resolve_file_role, role_error,
};

/// The provider `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` describe: that of the
/// model the owner's own settings start on, which is `$SERVO_MODEL`, else
/// `model.default` from a `-c` override or the user config. A project's choice of
/// model never moves them to another provider.
///
/// An owner who names no model and defines no provider has only the environment to
/// define one with, so they describe the one `selected` is served by.
pub(super) fn env_provider(
    env: &BTreeMap<String, String>,
    merged: &Value,
    origins: &Origins,
    (owners, _): &(Value, Origins),
    providers: &BTreeMap<String, ProviderConfig>,
    selected: &str,
) -> Option<String> {
    let owned = if from_override(origins, &["model", "default"]) {
        merged.pointer("/model/default")
    } else {
        owners.pointer("/model/default")
    };
    let spec = env_model(env, origins).or_else(|| owned.and_then(Value::as_str));
    match spec {
        Some(spec) => model::resolve(spec, providers, env_provides(env), "model.default")
            .ok()
            .map(|model| model.provider),
        None => owners
            .get("providers")
            .and_then(Value::as_object)
            .is_none_or(serde_json::Map::is_empty)
            .then(|| selected.to_owned()),
    }
}

/// The `extra_body` of each provider in `owners`.
fn owner_extra_body(owners: &Value) -> OwnerExtraBody {
    let providers = owners.get("providers").and_then(Value::as_object);
    let bodies = providers
        .into_iter()
        .flatten()
        .filter_map(|(name, provider)| {
            let extra_body = provider.get("extra_body")?.as_object()?;
            (!extra_body.is_empty()).then(|| (name.clone(), extra_body.clone()))
        });
    OwnerExtraBody(bodies.collect())
}

/// The error of a config whose mode is `auto` and that has nobody to review.
pub(super) fn no_reviewer() -> ConfigError {
    ConfigError::global(
        "permissions.mode is auto, and only a project file names a model, which may not \
         review commands",
        "set model.permissions in ~/.servo/config.json",
    )
}

/// The owner's own files and flags as one, without any project's.
pub(super) fn owners(layers: &[files::LayerSource]) -> (Value, Origins) {
    let mut owners = Value::Object(serde_json::Map::new());
    let mut origins = Origins::new();
    for layer in layers {
        if layer.scope == ConfigScope::User {
            files::merge_origins(
                &mut owners,
                layer.value.clone(),
                &mut origins,
                &layer.origins,
            );
        }
    }
    (owners, origins)
}

/// Who reviews commands: the first of the owner's own `model.permissions`,
/// `model.decision`, and default model, in whose place a small model of its provider
/// reviews when Servo knows one. `merged` is where every key came from. Without `named`,
/// who it would be if the first were not set.
pub(super) fn reviewer(
    sources: &Sources,
    (owners, origins): &(Value, Origins),
    merged: &Origins,
    providers: &BTreeMap<String, ProviderConfig>,
    named: bool,
) -> Result<Option<ReviewerModel>, ConfigError> {
    let of_role = |name: &str| owned(name, sources, (owners, origins), providers);
    let own = if named { of_role("permissions")? } else { None };
    let chosen = if let Some(chosen) = own {
        Some(chosen)
    } else if let Some(chosen) = of_role("decision")? {
        Some(chosen)
    } else {
        starting(sources, (owners, origins), merged, providers)?
    };
    Ok(chosen.map(|(model, chosen_by)| {
        // The two roles name a model for this. The others name one to work with.
        let meant = matches!(&*chosen_by, "model.permissions" | "model.decision");
        // What serves the model somewhere else may not serve the small one.
        let moved = Variable::BaseUrl.set(&sources.env).is_some();
        match small_beside(&model, providers).filter(|_| !meant && !moved) {
            Some(small) => ReviewerModel {
                model: small,
                chosen_by: CHOSEN_BY_SERVO.to_owned(),
                stands_in_for: Some(model),
            },
            None => ReviewerModel {
                model,
                chosen_by,
                stands_in_for: None,
            },
        }
    }))
}

/// The model that the owner's own files name for `role`, and the key that does.
fn owned(
    role: &str,
    sources: &Sources,
    (owners, origins): (&Value, &Origins),
    providers: &BTreeMap<String, ProviderConfig>,
) -> Result<Option<(ResolvedModel, String)>, ConfigError> {
    let env_provides = env_provides(&sources.env);
    let spec = owners.pointer(&format!("/model/{role}"));
    let model = spec.and_then(Value::as_str).map(|spec| {
        resolve_file_role(role, spec, origins, providers, env_provides, None)
            .map(|model| (model, format!("model.{role}")))
    });
    model.transpose()
}

/// The model the owner starts sessions on, and what says so. Not the one a session is on,
/// which an agent's definition can choose.
fn starting(
    sources: &Sources,
    owners: (&Value, &Origins),
    merged: &Origins,
    providers: &BTreeMap<String, ProviderConfig>,
) -> Result<Option<(ResolvedModel, String)>, ConfigError> {
    let env_provides = env_provides(&sources.env);
    let flag = sources.overrides.iter().rev();
    let flag = flag
        .filter(|item| item.key.is_empty())
        .find_map(|item| item.value.as_str());
    if let Some(spec) = flag {
        let source = "--model";
        let model = model::resolve(spec, providers, env_provides, source)?;
        return Ok(Some((model, source.to_owned())));
    }
    if let Some(spec) = env_model(&sources.env, merged) {
        let source = "$SERVO_MODEL";
        let model = model::resolve(spec, providers, env_provides, source)
            .map_err(|error| error.with_source(source))?;
        return Ok(Some((model, source.to_owned())));
    }
    owned("default", sources, owners, providers)
}

impl Config {
    /// The model for work beside a session on `model`, on the owner's own account: their own
    /// `model.summarizer`, else a small one of the same provider, else `model`.
    pub(crate) fn beside(
        &self,
        model: ResolvedModel,
        env: &BTreeMap<String, String>,
    ) -> ResolvedModel {
        if let Some(own) = &self.own_summarizer {
            return own.clone();
        }
        // What serves the model somewhere else may not serve the small one.
        let moved = Variable::BaseUrl.set(env).is_some();
        let small = small_beside(&model, &self.providers).filter(|_| !moved);
        small.unwrap_or(model)
    }
}

/// The small model that the provider of `model` serves beside it, when that is a
/// built-in one at its own address: a proxy may not serve it.
fn small_beside(
    model: &ResolvedModel,
    providers: &BTreeMap<String, ProviderConfig>,
) -> Option<ResolvedModel> {
    let provider = providers.get(&model.provider)?;
    let preset = provider.preset?;
    let own = |url: &str| Preset::at(url).is_some_and(|at| at.name == preset.name);
    let moved = provider.base_url.as_deref().is_some_and(|url| !own(url));
    if moved {
        return None;
    }
    let small = preset.small_for(&model.id)?;
    Some(ResolvedModel {
        provider: model.provider.clone(),
        id: small.to_owned(),
    })
}

/// `providers` with the decision models that each of them last listed.
pub(super) fn with_listed_decisions(
    providers: BTreeMap<String, ProviderConfig>,
    env: &BTreeMap<String, String>,
    overridden: &BTreeSet<KeyPath>,
) -> BTreeMap<String, ProviderConfig> {
    let listings = ModelListings::under_home(env);
    providers
        .into_iter()
        .map(|(name, provider)| {
            let alone = BTreeMap::from([(name.clone(), provider.clone())]);
            let listing = extract::endpoint_for((&name, None), &alone, env, false, overridden)
                .ok()
                .and_then(|endpoint| listings.read(&endpoint));
            (name, provider.with_listed_decisions(listing.as_deref()))
        })
        .collect()
}

/// Refuse a decision model for a role that holds a conversation or writes prose.
pub(super) fn refuse_decision_model(
    role: &str,
    model: &ResolvedModel,
    providers: &BTreeMap<String, ProviderConfig>,
    origins: &Origins,
) -> Result<(), ConfigError> {
    let decides = providers
        .get(&model.provider)
        .is_some_and(|provider| provider.api_for(&model.id) == SYSTEMONE_API);
    if !decides {
        return Ok(());
    }
    Err(extract::located(
        origins,
        &vec!["model".to_owned(), role.to_owned()],
        format!(
            "model.{role} is {}/{}, a decision model, which answers questions and cannot hold a \
             conversation",
            model.provider, model.id
        ),
        format!(
            "set model.{role} to an ordinary model, and use this one for model.permissions or \
             model.decision"
        ),
    ))
}

/// The catalogues this process has parsed, by cache file. Parsing one costs more
/// than the rest of a read, and every child session, reload and session switch
/// reads again.
static PARSED: Mutex<BTreeMap<PathBuf, (FileStamp, ModelCatalog)>> = Mutex::new(BTreeMap::new());

/// [`read_catalog`], parsing the file only when it changed since the last read.
fn parsed_catalog(path: Option<&Path>) -> ModelCatalog {
    // Stamped before it is read, so a refresh in between leaves a stamp that no
    // longer matches.
    let Some((path, stamp)) = path.and_then(|path| Some((path, FileStamp::of(path)?))) else {
        return read_catalog(path);
    };
    let mut parsed = PARSED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((held, catalog)) = parsed.get(path)
        && *held == stamp
    {
        return catalog.clone();
    }
    let catalog = read_catalog(Some(path));
    // An empty one is what a failed read gives, which must not stand for the file.
    if catalog != ModelCatalog::default() {
        parsed.insert(path.to_path_buf(), (stamp, catalog.clone()));
    }
    catalog
}

/// The configuration files as one read found them, merged and validated once.
///
/// Every view comes from that read, so the views of one value agree with each
/// other and cost no further file reads. It is a snapshot: an edit to a file, or
/// a refreshed model catalogue, is seen by the next [`read`](Self::read), so keep
/// one no longer than the operation it was read for.
#[derive(Clone)]
pub struct LoadedConfig {
    pub(super) sources: Sources,
    pub(super) layers: Layers,
    pub(super) settings: Settings,
    /// Read by the first view that prices or sizes a model.
    catalog: OnceLock<ModelCatalog>,
}

/// The layers and the environment hold headers and keys, so neither is printed.
impl fmt::Debug for LoadedConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadedConfig")
            .field("cwd", &self.sources.cwd)
            .finish_non_exhaustive()
    }
}

/// The error of a config that names no default model, in which `nothing` says that no
/// provider is set up either.
pub(super) fn no_model(nothing: bool) -> ConfigError {
    ConfigError::global(
        "model is not set",
        match nothing {
            true => {
                "run servo to set a provider up, or use servo provider add with --model and --default"
            }
            false => {
                "set model.default in ~/.servo/config.json or a .servo.json, set $SERVO_MODEL, \
                 or pass -m <provider>/<model-id>"
            }
        },
    )
}

/// What the roles of a config come to, before any key is read.
pub(super) struct Resolved {
    /// `None` when no default model resolved.
    pub(super) roles: Option<ModelRoles>,
    /// The roles that name a model which did not resolve.
    pub(super) left_out: Vec<&'static str>,
    /// Where the default model is served from.
    pub(super) endpoint: Option<Endpoint>,
    /// Where the key of each provider that was checked comes from. `None` for one that
    /// cannot be used as it is.
    keys: BTreeMap<String, Option<KeySource>>,
    pub(super) backups: Backups,
    pub(super) reviewer: Option<ReviewerModel>,
    own_summarizer: Option<ResolvedModel>,
    env_provider: Option<String>,
    /// With what the environment says of one of them.
    providers: BTreeMap<String, ProviderConfig>,
    owners: (Value, Origins),
    overridden: BTreeSet<KeyPath>,
}

impl Resolved {
    fn endpoint(
        &self,
        model: &ResolvedModel,
        env: &BTreeMap<String, String>,
    ) -> Result<Endpoint, ConfigError> {
        extract::endpoint_for(
            (&model.provider, Some(&model.id)),
            &self.providers,
            env,
            self.env_provider.as_ref() == Some(&model.provider),
            &self.overridden,
        )
    }

    /// Where the key for `model` comes from. A provider is checked once, and `named` says in
    /// its error what chose it.
    pub(super) fn key_of(
        &mut self,
        model: &ResolvedModel,
        env: &BTreeMap<String, String>,
        problems: &mut Problems,
        named: impl FnOnce(ConfigError) -> ConfigError,
    ) -> Result<Option<KeySource>, ConfigError> {
        if let Some(key) = self.keys.get(&model.provider) {
            return Ok(key.clone());
        }
        let endpoint = self.endpoint(model, env).map_err(named);
        let key = problems.keep(endpoint)?.map(|endpoint| endpoint.key);
        self.keys.insert(model.provider.clone(), key.clone());
        Ok(key)
    }
}

impl LoadedConfig {
    /// Read and validate every layer `sources` names, without resolving a model.
    pub fn read(sources: &Sources) -> Result<Self, ConfigError> {
        let mut sources = sources.clone();
        let layers = read_layers(&mut sources, &mut Problems::stop_at_first())?;
        Self::from_layers(sources, layers)
    }

    /// [`read`](Self::read), leaving `sources` and the config holding the trust review
    /// (see [`Sources::review`]) when the read had no need of one too, and when it was
    /// refused for want of trust.
    ///
    /// The project is walked after its files are read, so a file written while they were
    /// being read is not taken for the one that is trusted. A review `sources` held before
    /// is let go of for the same reason. Under
    /// [`ProjectConfigPolicy::UserOnly`](super::ProjectConfigPolicy::UserOnly) no file of
    /// the project is read, nothing is walked, and no review is held.
    pub fn read_reviewed(sources: &mut Sources) -> Result<Self, ConfigError> {
        sources.held = None;
        let layers = read_layers(sources, &mut Problems::stop_at_first())?;
        sources.hold_review();
        Self::from_layers(sources.clone(), layers)
    }

    pub(super) fn from_layers(sources: Sources, layers: Layers) -> Result<Self, ConfigError> {
        let settings = extract::extract(
            &layers.value,
            &layers.origins,
            &sources.env,
            &layers.sources,
        )?;
        Ok(Self {
            sources,
            layers,
            settings,
            catalog: OnceLock::new(),
        })
    }

    /// Where this was read from, holding the trust review the read made, if it had to
    /// make one. Registering plugins from these walks the project no second time.
    #[must_use]
    pub fn sources(&self) -> &Sources {
        &self.sources
    }

    /// The trust-gated project config this read left out. Empty under
    /// [`ProjectConfigPolicy::UserOnly`](super::ProjectConfigPolicy::UserOnly), which
    /// looked for none.
    #[must_use]
    pub fn skipped(&self) -> &[ProjectTrustGate] {
        &self.layers.skipped
    }

    /// The same read without `SERVO_BASE_URL` and `SERVO_API_KEY_ENV`, which
    /// belong to the default model: a role on another provider keeps its own
    /// endpoint and key, as [`Config::resolve_role`] resolves it.
    #[must_use]
    pub fn without_default_overrides(&self) -> Self {
        let mut without = self.clone();
        for variable in [Variable::BaseUrl, Variable::KeyEnv] {
            without.sources.env.remove(variable.name());
        }
        without
    }

    /// The model the files and environment select, or `model_flag` as a
    /// `(spec, where it came from)` pair, with the endpoint that serves it.
    pub fn config(&self, model_flag: Option<(&str, &str)>) -> Result<Config, ConfigError> {
        let (sources, settings) = (&self.sources, &self.settings);
        let resolved = self.resolve(model_flag, &mut Problems::stop_at_first())?;
        // Nothing is missing from a read that stops at the first problem.
        let (Some(roles), Some(endpoint)) = (resolved.roles, resolved.endpoint) else {
            return Err(no_model(resolved.providers.is_empty()));
        };
        Ok(Config {
            env_provider: resolved.env_provider,
            model: roles.default.clone(),
            model_roles: roles,
            backups: resolved.backups,
            reviewer: resolved.reviewer,
            own_summarizer: resolved.own_summarizer,
            owner_extra_body: owner_extra_body(&resolved.owners.0),
            endpoint,
            providers: resolved.providers,
            sandbox: settings.sandbox.clone(),
            bash: settings.bash.clone(),
            budgets: settings.budgets.clone(),
            tui: settings.tui.clone(),
            plugins: settings.plugins.clone(),
            telemetry: settings.telemetry.clone(),
            logging: settings.logging.clone(),
            session: settings.session.clone(),
            trust: settings.trust,
            catalog: self.catalog().clone(),
            listings: ModelListings::under_home(&sources.env),
            permissions: settings.permissions.clone(),
            overridden: resolved.overridden,
            key_env_named: Variable::KeyEnv.set(&sources.env).map(str::to_owned),
        })
    }

    /// The model of each role and what serves it, with every check that needs no key.
    pub(super) fn resolve(
        &self,
        model_flag: Option<(&str, &str)>,
        problems: &mut Problems,
    ) -> Result<Resolved, ConfigError> {
        let (sources, settings) = (&self.sources, &self.settings);
        let (merged, origins) = (&self.layers.value, &self.layers.origins);
        let providers = self.providers();
        let owners = owners(&self.layers.sources);
        let overridden = overridden_keys(origins);

        let mut left_out = Vec::new();
        let default = self.default_role(model_flag, &providers);
        let roles = match problems.keep(default)? {
            Some(default) => Some(self.roles(default, &providers, &mut left_out, problems)?),
            None => None,
        };
        if let Some(roles) = &roles {
            for (name, model) in [
                ("default", &roles.default),
                ("summarizer", &roles.summarizer),
            ] {
                // One that nothing names is the default, which is said of that.
                if name != "default" && *model == roles.default {
                    continue;
                }
                problems.keep(refuse_decision_model(name, model, &providers, origins))?;
            }
        }
        let env_provider = roles.as_ref().and_then(|roles| {
            let selected = &roles.default.provider;
            env_provider(&sources.env, merged, origins, &owners, &providers, selected)
        });
        let reviewer = reviewer(sources, &owners, origins, &settings.providers, true);
        let reviewer = problems.keep(reviewer)?.flatten();
        let own_summarizer = owned(
            "summarizer",
            sources,
            (&owners.0, &owners.1),
            &settings.providers,
        );
        let own_summarizer = problems.keep(own_summarizer)?.flatten();
        // A mode that nobody set must not keep a session from starting.
        if reviewer.is_none()
            && problems.errors.is_empty()
            && settings.permissions.mode == PermissionMode::Auto
            && !settings.permissions.mode_is_default()
        {
            problems.keep::<()>(Err(no_reviewer()))?;
        }

        let described = env_provider.as_deref();
        let providers = extract::moved_by_env(providers, described, &sources.env, &overridden);
        let mut resolved = Resolved {
            roles: None,
            left_out,
            endpoint: None,
            keys: BTreeMap::new(),
            backups: Backups::default(),
            reviewer,
            own_summarizer: own_summarizer.map(|(model, _)| model),
            env_provider,
            providers,
            owners,
            overridden,
        };
        if let Some(roles) = roles {
            let endpoint = resolved.endpoint(&roles.default, &sources.env);
            resolved.endpoint = problems.keep(endpoint)?;
            let key = resolved.endpoint.as_ref().map(|at| at.key.clone());
            resolved.keys.insert(roles.default.provider.clone(), key);
            // After the default's provider, which may be one that only the environment
            // defines.
            let backups = Backups::read(merged, &resolved.providers, origins);
            if let Some(backups) = problems.keep(backups)? {
                for model in [&roles.default, &roles.summarizer] {
                    problems.keep(backups.refuse_decision_models(
                        model,
                        &resolved.providers,
                        origins,
                    ))?;
                }
                resolved.backups = backups;
            }
            for (name, role) in [
                ("summarizer", &roles.summarizer),
                ("decision", &roles.decision),
            ] {
                let origin = origins.get(&vec!["model".to_owned(), name.to_owned()]);
                let origin = origin.map(PathBuf::as_path);
                resolved.key_of(role, &sources.env, problems, |error| {
                    role_error(error, name, origin)
                })?;
            }
            resolved.roles = Some(roles);
        }

        // A configured knob is checked against what is known about its model
        // (ADR-0041), so the catalog is read before the config is built.
        let listings = ModelListings::under_home(&sources.env);
        let checked = extract::check_request_against_facts(
            &resolved.providers,
            |provider, id| {
                let model = ResolvedModel {
                    provider: provider.to_owned(),
                    id: id.to_owned(),
                };
                let endpoint = resolved.endpoint(&model, &sources.env).ok();
                let entry = (provider, &resolved.providers[provider]);
                facts::known(self.catalog(), &listings, entry, endpoint.as_ref(), id)
            },
            !self.catalog().is_empty(),
            catalog_cache(&sources.env).as_deref(),
            origins,
        );
        problems.keep(checked)?;
        Ok(resolved)
    }

    /// The model a session starts on: that of the flag (or the inherited parent selector
    /// passed to [`load_with`](super::load_with)), then `SERVO_MODEL`, then the files.
    fn default_role(
        &self,
        model_flag: Option<(&str, &str)>,
        providers: &BTreeMap<String, ProviderConfig>,
    ) -> Result<ResolvedModel, ConfigError> {
        let (env, origins) = (&self.sources.env, &self.layers.origins);
        let env_provides = env_provides(env);
        if let Some((value, source)) = model_flag {
            return model::resolve(value, providers, env_provides, source);
        }
        if let Some(value) = env_model(env, origins) {
            let source = Variable::Model.source();
            return model::resolve(value, providers, env_provides, &source)
                .map_err(|error| error.with_source(source));
        }
        let value = self.layers.value.pointer("/model/default");
        let Some(value) = value.and_then(Value::as_str) else {
            return Err(no_model(providers.is_empty()));
        };
        resolve_file_role("default", value, origins, providers, env_provides, None)
    }

    /// The models of the other roles, which are `default` where no file names one.
    fn roles(
        &self,
        default: ResolvedModel,
        providers: &BTreeMap<String, ProviderConfig>,
        left_out: &mut Vec<&'static str>,
        problems: &mut Problems,
    ) -> Result<ModelRoles, ConfigError> {
        let mut other = |role: &'static str| {
            let value = self.layers.value.pointer(&format!("/model/{role}"));
            let Some(value) = value.and_then(Value::as_str) else {
                return Ok(default.clone());
            };
            let model = resolve_file_role(
                role,
                value,
                &self.layers.origins,
                providers,
                env_provides(&self.sources.env),
                Some(&default.provider),
            );
            Ok(problems.keep(model)?.unwrap_or_else(|| {
                left_out.push(role);
                default.clone()
            }))
        };
        Ok(ModelRoles {
            summarizer: other("summarizer")?,
            decision: other("decision")?,
            default: default.clone(),
        })
    }

    /// The configured providers, with what the catalog and their own lists know of their
    /// models.
    pub(super) fn providers(&self) -> BTreeMap<String, ProviderConfig> {
        let cataloged = self.settings.providers.iter().map(|(name, provider)| {
            let provider = provider.clone().with_cataloged_apis(self.catalog());
            (name.clone(), provider)
        });
        with_listed_decisions(
            cataloged.collect(),
            &self.sources.env,
            &overridden_keys(&self.layers.origins),
        )
    }

    /// Everything that needs no model or credential.
    ///
    /// `servo session inspect --system-prompt` has to answer on a machine that has not been
    /// pointed at an endpoint yet: the prompt is the same whichever model serves it, and
    /// asking for its size should not cost an API key.
    #[must_use]
    pub fn prompt_setup(&self) -> PromptSetup {
        let env = &self.sources.env;
        let settings = &self.settings;
        let merged = &self.layers.value;
        let mut sensitive_values = Vec::new();
        let push = |values: &mut Vec<String>, value: &str| {
            if !value.is_empty() {
                values.push(value.to_owned());
            }
        };
        for provider in settings.providers.values() {
            for value in servo_agent_sdk::secret_header_values(&provider.headers) {
                push(&mut sensitive_values, value);
            }
            for value in provider.secrets() {
                push(&mut sensitive_values, &value);
            }
            if let Some(name) = &provider.api_key_env
                && let Some(value) = env.get(name)
            {
                push(&mut sensitive_values, value);
            }
        }
        if let Some(name) = Variable::KeyEnv.set(env)
            && let Some(value) = env.get(name)
        {
            push(&mut sensitive_values, value);
        }
        sensitive_values.sort();
        sensitive_values.dedup();
        let env_provides = env_provides(env);
        let default_model = self.default_model();
        let role_models: Vec<_> = ["/model/summarizer", "/model/decision", "/model/permissions"]
            .iter()
            .filter_map(|pointer| merged.pointer(pointer).and_then(Value::as_str))
            .filter_map(|spec| {
                model::resolve_role(spec, &settings.providers, env_provides, "model").ok()
            })
            .collect();
        let backups = Backups::named(merged, &settings.providers);
        let providers = self.providers();
        let env_provider = default_model.as_ref().and_then(|model| {
            env_provider(
                env,
                merged,
                &self.layers.origins,
                &owners(&self.layers.sources),
                &providers,
                &model.provider,
            )
        });
        let env_key = Variable::KeyEnv.set(env).is_some();
        let pricing = price_table(&settings.providers, self.catalog().price_catalog());
        let runtime = RuntimeSelection {
            providers,
            env_provider,
            default_provider: default_model.as_ref().map(|model| model.provider.clone()),
            role_providers: role_models
                .iter()
                .map(|model| model.provider.clone())
                .collect(),
            default_model,
            role_models: role_models.into_iter().chain(backups).collect(),
            env_provides,
            env_key,
            sandbox_mode: settings.sandbox.mode.clone(),
        };
        PromptSetup {
            budgets: settings.budgets.clone(),
            output_instructions: settings.session.output_instructions.clone(),
            plugins: settings.plugins.clone(),
            sensitive_values,
            trust: settings.trust,
            runtime,
            pricing,
            tui: settings.tui.clone(),
            default_timeout_s: applied_timeout(
                None,
                settings.bash.default_timeout_s,
                settings.bash.max_timeout_s,
            ),
        }
    }

    /// The model a session starts on, when it is named and resolves.
    fn default_model(&self) -> Option<ResolvedModel> {
        let (env, settings) = (&self.sources.env, &self.settings);
        let env_provides = env_provides(env);
        let (value, source) = if let Some(value) = env_model(env, &self.layers.origins) {
            (value, "$SERVO_MODEL")
        } else {
            let value = self.layers.value.pointer("/model/default")?;
            (value.as_str()?, "model.default")
        };
        model::resolve(value, &settings.providers, env_provides, source).ok()
    }

    /// The provider the default model is served by, when that model resolves.
    pub(super) fn default_provider(&self) -> Option<String> {
        self.default_model().map(|model| model.provider)
    }

    /// The permission settings.
    #[must_use]
    pub fn permissions(&self) -> PermissionsConfig {
        self.settings.permissions.clone()
    }

    /// What the config says of sites for the browser, each with the file that says it.
    #[must_use]
    pub fn sites(&self) -> Vec<(SiteRule, PathBuf)> {
        let mut all = Vec::new();
        for layer in &self.layers.sources {
            let sites = layer.value.pointer("/browser/sites");
            for (site, value) in sites.and_then(Value::as_object).into_iter().flatten() {
                let rule = SiteRule::new(site, value == "allow");
                all.push((rule, layer.path.clone()));
            }
        }
        all
    }

    /// The sandbox settings and plugin entries.
    #[must_use]
    pub fn sandbox_setup(&self) -> SandboxSetup {
        SandboxSetup {
            sandbox: self.settings.sandbox.clone(),
            plugins: self.settings.plugins.clone(),
        }
    }

    /// What stored sessions may take on disk, which is the person's to say and so the
    /// same in every project.
    #[must_use]
    pub fn storage(&self) -> StorageConfig {
        self.settings.session.storage.clone()
    }

    /// Whether to look for a newer Servo.
    #[must_use]
    pub fn update(&self) -> UpdateConfig {
        self.settings.update
    }

    /// The settings of the Agent Plugins that are installed.
    #[must_use]
    pub fn packages(&self) -> &PackagesConfig {
        &self.settings.packages
    }

    /// What an app shows.
    #[must_use]
    pub fn app(&self) -> AppConfig {
        self.settings.app
    }

    /// The terminal surface settings.
    #[must_use]
    pub fn tui(&self) -> TuiConfig {
        self.settings.tui.clone()
    }

    /// The model that reviews commands, or with `named` unset the one that would if
    /// `model.permissions` named none.
    ///
    /// # Errors
    ///
    /// The model the config names for it does not resolve.
    pub fn reviewer(&self, named: bool) -> Result<Option<ReviewerModel>, ConfigError> {
        let owners = owners(&self.layers.sources);
        let (origins, providers) = (&self.layers.origins, &self.settings.providers);
        reviewer(&self.sources, &owners, origins, providers, named)
    }

    /// The settings of a session.
    #[must_use]
    pub fn session(&self) -> SessionConfig {
        self.settings.session.clone()
    }

    fn catalog(&self) -> &ModelCatalog {
        self.catalog
            .get_or_init(|| parsed_catalog(catalog_cache(&self.sources.env).as_deref()))
    }
}

#[cfg(test)]
mod tests;

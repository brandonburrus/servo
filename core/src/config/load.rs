//! Reading the layers, merging them in order, and resolving the result.

use servo_agent_sdk::{AGENT_DEFINITION_PARENTS, SKILL_PARENTS};

use super::*;

/// Whether the `-c` layer is what set `key`.
pub(super) fn from_override(origins: &Origins, key: &[&str]) -> bool {
    let key: Vec<String> = key.iter().map(|segment| (*segment).to_owned()).collect();
    origins
        .get(&key)
        .is_some_and(|origin| origin.as_path() == Path::new(OVERRIDE_SOURCE))
}

/// Every key path the `-c` layer set.
pub(super) fn overridden_keys(origins: &Origins) -> BTreeSet<Vec<String>> {
    origins
        .iter()
        .filter(|(_, origin)| origin.as_path() == Path::new(OVERRIDE_SOURCE))
        .map(|(key, _)| key.clone())
        .collect()
}

/// `SERVO_MODEL`, unless a `-c model.default` outranks it.
pub(super) fn env_model<'a>(
    env: &'a BTreeMap<String, String>,
    origins: &Origins,
) -> Option<&'a String> {
    env.get("SERVO_MODEL")
        .filter(|_| !from_override(origins, &["model", "default"]))
}

/// The `-c` overrides as one layer, checked as user config is.
pub(super) fn override_layer(overrides: &[Override]) -> Result<(Value, Origins), ConfigError> {
    let source = Path::new(OVERRIDE_SOURCE);
    let mut layer = Value::Object(Map::new());
    for item in overrides {
        insert_at(&mut layer, &item.key, item.value.clone());
    }
    experimental::refuse_unreleased(&layer, source)?;
    schema::check_layer(&layer, source, false)?;
    let mut origins = Origins::new();
    files::collect_origins(&layer, &mut Vec::new(), source, &mut origins);
    Ok((layer, origins))
}

/// Put `value` at `key` inside the object `target`, replacing whatever stands in
/// the way: a later `-c a=1` after `-c a.b=2` means `a` is `1`.
pub(super) fn insert_at(target: &mut Value, key: &[String], value: Value) {
    let Some((last, parents)) = key.split_last() else {
        return;
    };
    let mut at = target;
    for segment in parents {
        let Value::Object(map) = at else {
            return;
        };
        let entry = map
            .entry(segment.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        at = entry;
    }
    if let Value::Object(map) = at {
        map.insert(last.clone(), value);
    }
}

/// Load and validate the configuration for `sources`, with the `-m` value if given.
pub fn load(sources: &Sources, model_flag: Option<&str>) -> Result<Config, ConfigError> {
    load_with(sources, model_flag.map(|model| (model, "--model")))
}

/// [`load`], with the model's own label chosen by the caller.
///
/// A child session that names no model of its own uses its parent's, and an error
/// about it has to say where that came from rather than point at a `-m` the child
/// never got.
pub fn load_with(
    sources: &Sources,
    model_flag: Option<(&str, &str)>,
) -> Result<Config, ConfigError> {
    load_with_report(sources, model_flag).map(|(config, _)| config)
}

/// [`load_with`], also returning any trust-gated project config skipped under
/// [`ProjectConfigPolicy::SkipUntrusted`].
pub fn load_with_report(
    sources: &Sources,
    model_flag: Option<(&str, &str)>,
) -> Result<(Config, Vec<ProjectTrustGate>), ConfigError> {
    let loaded = LoadedConfig::read(sources)?;
    let config = loaded.config(model_flag)?;
    Ok((config, loaded.skipped().to_vec()))
}

/// Resolve a role value from config, attaching the file that supplied it.
///
/// An environment-only provider stands in only for the selected default; a
/// different role provider must be defined in config or supplied by an env key
/// variable that exists.
pub(super) fn resolve_file_role(
    role: &str,
    value: &str,
    origins: &Origins,
    providers: &BTreeMap<String, ProviderConfig>,
    env_provides: bool,
    default_provider: Option<&str>,
) -> Result<ResolvedModel, ConfigError> {
    let path = vec!["model".to_owned(), role.to_owned()];
    let origin = origins.get(&path).cloned();
    let label = match &origin {
        Some(file) if role == "default" => file.display().to_string(),
        Some(file) => format!("{} (model.{role})", file.display()),
        None => format!("model.{role}"),
    };
    let resolve = |env_provides: bool| match role {
        "default" => model::resolve(value, providers, env_provides, &label),
        _ => model::resolve_role(value, providers, env_provides, &label),
    };
    let resolved = resolve(env_provides).map_err(|error| match &origin {
        Some(file) => ConfigError::file(file, error.problem(), error.hint()),
        None => error,
    })?;
    let env_accepts = match default_provider {
        None => env_provides,
        Some(default) => env_provides && resolved.provider == default,
    };
    if !providers.contains_key(&resolved.provider) && !env_accepts {
        let error = resolve(false).expect_err("undefined provider");
        return Err(match &origin {
            Some(file) => ConfigError::file(file, error.problem(), error.hint()),
            None => error,
        });
    }
    Ok(resolved)
}

/// Attach the role that selected a provider and the file that set the role to an
/// endpoint or credential error.
///
/// A credential error keeps its `$VAR` source, because that variable is what the
/// reader has to set, and names the role and file in the problem instead.
pub(super) fn role_error(error: ConfigError, role: &str, origin: Option<&Path>) -> ConfigError {
    let role_key = format!("model.{role}");
    match (error.source(), origin) {
        (Some(source), Some(file)) => ConfigError::global(
            format!("{} ({role_key} in {})", error.problem(), file.display()),
            error.hint(),
        )
        .with_source(source),
        (Some(source), None) => {
            ConfigError::global(format!("{} ({role_key})", error.problem()), error.hint())
                .with_source(source)
        }
        (None, Some(file)) => ConfigError::file(
            file,
            format!("{role_key}: {}", error.problem()),
            error.hint(),
        ),
        (None, None) => {
            ConfigError::global(format!("{role_key}: {}", error.problem()), error.hint())
        }
    }
}

/// Read and validate every setting needed to describe the sandbox, without a model.
pub fn load_sandbox_config(sources: &Sources) -> Result<SandboxSetup, ConfigError> {
    Ok(LoadedConfig::read(sources)?.sandbox_setup())
}

/// Read and validate every setting, and answer the permission ones, without a
/// model.
pub fn load_permissions_config(sources: &Sources) -> Result<PermissionsConfig, ConfigError> {
    Ok(LoadedConfig::read(sources)?.permissions())
}

/// Whether `cwd` sits inside a repository, identified by a `.git` entry at it
/// or an ancestor.
pub fn in_repository(cwd: &Path) -> bool {
    files::repository_root(cwd).is_some()
}

/// Every project `.servo.json` that applies to `cwd`, from the repository root
/// down to the working directory.
pub fn project_config_files(cwd: &Path) -> Vec<PathBuf> {
    files::project_files(cwd)
}

/// [`LoadedConfig::prompt_setup`] and any skipped trust-gated project config.
pub fn load_prompt_config_report(
    sources: &Sources,
) -> Result<(PromptSetup, Vec<ProjectTrustGate>), ConfigError> {
    let loaded = LoadedConfig::read(sources)?;
    Ok((loaded.prompt_setup(), loaded.skipped().to_vec()))
}

/// Every price and cache rate the providers state, at the provider and at the
/// model, over zero for a local server and the models.dev cache's prices for any other
/// model nothing states one for.
pub(super) fn price_table(
    providers: &BTreeMap<String, ProviderConfig>,
    catalog: PriceCatalog,
) -> PriceTable {
    let mut table = PriceTable::new().with_catalog(catalog.clone());
    for (name, provider) in providers {
        table = table.with_catalog_name(name, provider.catalog_name(name));
        if let Some(pricing) = &provider.pricing {
            table = table.with_provider(name, pricing.clone());
        } else if provider.is_free()
            && let Ok(free) = Pricing::per_mtok(0.0, 0.0)
        {
            table = table.with_provider(name, free);
        } else {
            // By its address, because the price is of whoever is there.
            let jev = provider.url_for(SYSTEMONE_API).and_then(Preset::at);
            for id in jev.map_or(&[][..], |preset| preset.jev) {
                let (input, output) = super::presets::JEV_PRICE;
                if catalog.get(provider.catalog_name(name), id).is_none()
                    && let Ok(pricing) = Pricing::per_mtok(input, output)
                {
                    table = table.with_model(name, *id, pricing);
                }
            }
        }
        if !provider.cache_rates.is_empty() {
            table = table.with_provider_cache(name, provider.cache_rates);
        }
        for (id, profile) in &provider.models {
            if let Some(pricing) = &profile.pricing {
                table = table.with_model(name, id, pricing.clone());
            }
            if !profile.cache_rates.is_empty() {
                table = table.with_model_cache(name, id, profile.cache_rates);
            }
        }
    }
    table
}

/// Where the models.dev cache sits under the servo home `env` names.
pub(super) fn catalog_cache(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    files::servo_home(env).map(|home| ModelCatalog::cache_path(&home))
}

/// The models.dev cache at `path`; none, or one that cannot be read, is an empty
/// catalog.
pub(super) fn read_catalog(path: Option<&Path>) -> ModelCatalog {
    path.map(ModelCatalog::load).unwrap_or_default()
}

/// Read the TUI settings after validating the rest of the config, without
/// resolving a model or endpoint.
pub fn load_tui_config(sources: &Sources) -> Result<TuiConfig, ConfigError> {
    Ok(LoadedConfig::read(sources)?.tui())
}

/// Read what an app shows after validating the rest of the config, without resolving a
/// model or endpoint.
pub fn load_app_config(sources: &Sources) -> Result<AppConfig, ConfigError> {
    Ok(LoadedConfig::read(sources)?.app())
}

/// Read the settings of a session after validating the rest of the config, without
/// resolving a model or endpoint.
pub fn load_session_config(sources: &Sources) -> Result<SessionConfig, ConfigError> {
    Ok(LoadedConfig::read(sources)?.session())
}

#[derive(Clone)]
pub(super) struct Layers {
    pub(super) value: Value,
    pub(super) origins: Origins,
    /// Each file that was merged, in merge order, for the plugins that need what
    /// one file said apart from the others.
    pub(super) sources: Vec<files::LayerSource>,
    pub(super) skipped: Vec<ProjectTrustGate>,
    /// Each value that was skipped, in the order its file would have been merged.
    pub(super) waiting: Vec<Waiting>,
}

impl Layers {
    /// Merge what the user's file `path` says over what is here.
    pub(super) fn add_user(&mut self, path: &Path, shared: bool, value: Value, origins: &Origins) {
        self.sources.push(files::LayerSource {
            scope: ConfigScope::User,
            shared,
            path: path.to_path_buf(),
            value: value.clone(),
            origins: origins.clone(),
        });
        files::merge_origins(&mut self.value, value, &mut self.origins, origins);
    }
}

/// One value of a project file that is left out until the project is trusted.
#[derive(Clone)]
pub(super) struct Waiting {
    pub(super) path: PathBuf,
    pub(super) key: files::KeyPath,
    pub(super) value: Value,
}

/// Leave the gated keys of `layer` out, and return what they held.
fn hold_gated(layer: &mut files::ProjectLayer) -> Vec<Waiting> {
    let leaves = |value: &Value| {
        let mut leaves = Vec::new();
        edit::collect_leaves(value, &mut Vec::new(), &mut leaves);
        leaves
    };
    let whole = leaves(&layer.value);
    files::strip_gated(layer);
    let kept = leaves(&layer.value);
    whole
        .into_iter()
        .filter(|leaf| !kept.contains(leaf))
        .map(|(key, value)| Waiting {
            path: layer.path.clone(),
            key,
            value,
        })
        .collect()
}

/// The key by which a plugin is told which of the project's directories to look in.
const PROJECT_DIRS: &str = "project_dirs";

/// Whether `value`, which is at `path` in a config, sets [`PROJECT_DIRS`] to more than a start
/// looks in by default. It then opens files there too, and only a walk of the whole project
/// finds one that is new. The key counts wherever it is, because this is asked before anything
/// says which plugins there are.
fn looks_elsewhere(path: &[&str], value: &Value) -> bool {
    match path {
        [plugin, PROJECT_DIRS] => return !are_default_dirs(plugin, value),
        path if path.contains(&PROJECT_DIRS) => return true,
        _ => {}
    }
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(name, value)| looks_elsewhere(&[path, &[name.as_str()]].concat(), value)),
        Value::Array(items) => items.iter().any(|item| looks_elsewhere(path, item)),
        _ => false,
    }
}

/// Whether `value`, set as the `project_dirs` of `plugin`, names only folders that this plugin
/// looks in without it. The walk of a start then covers all it can open.
///
/// Each has to be spelled as the default is, because a file system can open one folder by
/// several names.
#[must_use]
pub fn are_default_dirs(plugin: &str, value: &Value) -> bool {
    let parents: &[&str] = match plugin {
        "skills" => &SKILL_PARENTS,
        "agents" => &AGENT_DEFINITION_PARENTS,
        _ => return false,
    };
    let is_default = |entry: &Value| {
        let entry = entry.as_str().and_then(|entry| entry.split_once('/'));
        entry.is_some_and(|(parent, folder)| folder == plugin && parents.contains(&parent))
    };
    value
        .as_array()
        .is_some_and(|entries| entries.iter().all(is_default))
}

pub(super) fn trust_error(error: TrustError) -> ConfigError {
    ConfigError::global(error.problem(), error.hint())
}

/// The keys of every value under `value`, name by name, which `path` leads to.
fn collect_leaf_paths(value: &Value, path: &mut Vec<String>, paths: &mut Vec<Vec<String>>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (name, child) in map {
                path.push(name.clone());
                collect_leaf_paths(child, path, paths);
                path.pop();
            }
        }
        _ if !path.is_empty() => paths.push(path.clone()),
        _ => {}
    }
}

/// The leaf keys of `layers`, each once, in the order they read in when written with dots.
pub(super) fn leaf_paths<'a>(layers: impl IntoIterator<Item = &'a Value>) -> Vec<Vec<String>> {
    let mut paths = Vec::new();
    for layer in layers {
        collect_leaf_paths(layer, &mut Vec::new(), &mut paths);
    }
    paths.sort_by_cached_key(|path| (path.join("."), path.clone()));
    paths.dedup();
    paths
}

/// Read those of `paths` that exist as layers of the user, lowest first.
pub(super) fn read_user_layers(
    sources: &Sources,
    paths: &[PathBuf],
) -> Result<Layers, ConfigError> {
    let mut layers = Layers {
        value: Value::Object(Map::new()),
        origins: Origins::new(),
        sources: Vec::new(),
        skipped: Vec::new(),
        waiting: Vec::new(),
    };
    for path in paths {
        if let Some((layer, _)) = files::read_layer(path, false)? {
            let layer = experimental::apply(sources, &layers.value, layer, path);
            let shared = Some(path) != sources.user_config.as_ref();
            layers.add_user(path, shared, layer.value, &layer.origins);
        }
    }
    Ok(layers)
}

/// Read every layer, oldest first, merging values and tracking their sources.
///
/// Project plugin/built-in keys are gated by the trust store. Security-owned
/// keys and external plugin fields have already been refused by the schema, so
/// this layer only decides whether the remaining gated keys may load. The review that
/// decides it stays in `sources`, for what is decided next from the same read.
pub(super) fn read_layers(sources: &mut Sources) -> Result<Layers, ConfigError> {
    let Layers {
        value: mut merged,
        mut origins,
        sources: mut merged_from,
        ..
    } = read_user_layers(sources, &sources.user_files())?;

    let mut project_layers = Vec::new();
    let mut gated_keys: Vec<Vec<String>> = Vec::new();
    for path in sources.project_files() {
        let layer = match &sources.instead {
            Some((instead, text)) if *instead == path => files::project_layer(&path, text)?,
            _ => files::read_project_layer(&path)?,
        };
        if let Some(layer) = layer {
            for key in &layer.gated {
                if !gated_keys.contains(key) {
                    gated_keys.push(key.clone());
                }
            }
            project_layers.push(layer);
        }
    }

    let layers = merged_from.iter().map(|layer| &layer.value);
    let mut layers = layers.chain(project_layers.iter().map(|layer| &layer.value));
    if layers.any(|layer| looks_elsewhere(&[], layer))
        || sources.overrides.iter().any(|item| {
            let path: Vec<&str> = item.key.iter().map(String::as_str).collect();
            looks_elsewhere(&path, &item.value)
        })
    {
        if sources.start != Start::Not {
            sources.start = Start::WithoutList;
        }
        sources.walk = ProjectWalk::default();
    }

    let mut skipped = Vec::new();
    let mut waiting = Vec::new();
    let ignore_all = sources.project_config == ProjectConfigPolicy::IgnoreUntrusted;
    if !project_layers.is_empty() && (ignore_all || !gated_keys.is_empty()) {
        sources.hold_review();
        let trust = ProjectTrust::from(&*sources.review().map_err(trust_error)?);
        let root = trust.root().clone();
        if trust.is_trusted() {
            for layer in &project_layers {
                // The trust is in what the review read, which was read after the config.
                if let Some(text) = &layer.text
                    && !trust.content().has(&layer.path, text)
                {
                    return Err(ConfigError::file(
                        &layer.path,
                        "changed while it was read",
                        "try again",
                    ));
                }
                schema::check_trusted_project(&layer.value, &layer.path, &layer.gated)?;
            }
        } else if ignore_all {
            let keys = leaf_paths(project_layers.iter().map(|layer| &layer.value));
            project_layers.clear();
            skipped.push(ProjectTrustGate::from_paths(root, keys).because(trust.why()));
        } else if sources.project_config == ProjectConfigPolicy::SkipUntrusted {
            for layer in &mut project_layers {
                waiting.extend(hold_gated(layer));
            }
            skipped.push(ProjectTrustGate::from_paths(root, gated_keys).because(trust.why()));
        } else {
            return Err(ConfigError::trust_required(
                ProjectTrustGate::from_paths(root, gated_keys).because(trust.why()),
            ));
        }
    }

    for mut layer in project_layers {
        narrow_project_sandbox(&mut layer.value, &merged, &origins, &layer.path)?;
        narrow_project_bash(&mut layer.value, &merged, &layer.path)?;
        narrow_project_permissions(&layer.value, &merged, &layer.path)?;
        narrow_project_rows(&mut layer.value, &merged, &layer.path)?;
        merged_from.push(files::LayerSource {
            scope: ConfigScope::Project,
            shared: false,
            path: layer.path.clone(),
            value: layer.value.clone(),
            origins: layer.origins.clone(),
        });
        files::merge_origins(&mut merged, layer.value, &mut origins, &layer.origins);
    }

    // `-c` is the person's own command line, above every file: it is not
    // narrowed as a project is, and it may set user-only keys.
    if sources.overrides.iter().any(|item| !item.key.is_empty()) {
        let (layer, _) = override_layer(&sources.overrides)?;
        let source = Path::new(OVERRIDE_SOURCE);
        let layer = experimental::apply(sources, &merged, layer, source);
        // Nearest of all, so a plugin that applies its own precedence between files
        // sees what the command line said as the last word.
        merged_from.push(files::LayerSource {
            scope: ConfigScope::User,
            shared: false,
            path: source.to_path_buf(),
            value: layer.value.clone(),
            origins: layer.origins.clone(),
        });
        files::merge_origins(&mut merged, layer.value, &mut origins, &layer.origins);
    }
    Ok(Layers {
        value: merged,
        origins,
        sources: merged_from,
        skipped,
        waiting,
    })
}

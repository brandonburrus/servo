//! Reading the layers, merging them in order, and resolving the result.

use servo_agent_plugin_sdk::{AGENT_DEFINITION_PARENTS, SKILL_PARENTS};

use super::env::{Pinned as _, Variable};
use super::*;

/// Whether the `-c` layer is what set `key`.
pub(super) fn from_override(origins: &Origins, key: &[&str]) -> bool {
    origins.has(&key.iter().map(|segment| (*segment).to_owned()).collect())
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
) -> Option<&'a str> {
    Variable::Model.get(env, origins, "")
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

impl Default for Layers {
    fn default() -> Self {
        Self {
            value: Value::Object(Map::new()),
            origins: Origins::new(),
            sources: Vec::new(),
            skipped: Vec::new(),
            waiting: Vec::new(),
        }
    }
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

/// What a read does with each thing that is wrong: a session stops at the first, and
/// `servo doctor` goes on without it and lists them all.
#[derive(Debug, Default)]
pub(super) struct Problems {
    goes_on: bool,
    pub(super) errors: Vec<ConfigError>,
    /// Each place that was read, in order.
    pub(super) layers: Vec<ConfigLayerDiagnosis>,
}

impl Problems {
    pub(super) fn stop_at_first() -> Self {
        Self::default()
    }

    pub(super) fn collect() -> Self {
        Self {
            goes_on: true,
            ..Self::default()
        }
    }

    /// Whether the read goes on after a problem.
    pub(super) fn goes_on(&self) -> bool {
        self.goes_on
    }

    /// The value of `result`, or nothing where the read goes on without it.
    pub(super) fn keep<T>(
        &mut self,
        result: Result<T, ConfigError>,
    ) -> Result<Option<T>, ConfigError> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(error) if self.goes_on => {
                // Two settings can be wrong for one reason.
                if !self.errors.contains(&error) {
                    self.errors.push(error);
                }
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Note what became of the layer at `path`, and return where the note is.
    fn note(&mut self, scope: ConfigScope, path: &Path, state: ConfigLayerState) -> usize {
        self.layers.push(ConfigLayerDiagnosis {
            scope,
            path: path.to_path_buf(),
            state,
            skipped_keys: Vec::new(),
            ignored_keys: Vec::new(),
        });
        self.layers.len() - 1
    }

    /// [`keep`](Self::keep) of what was read of the layer noted at `index`.
    fn keep_layer<T>(
        &mut self,
        index: usize,
        result: Result<T, ConfigError>,
    ) -> Result<Option<T>, ConfigError> {
        if let Err(error) = &result {
            self.layers[index].state = ConfigLayerState::Invalid {
                problem: error.problem().to_owned(),
                hint: error.hint().to_owned(),
            };
        }
        self.keep(result)
    }
}

/// Read those of `paths` that exist as layers of the user, lowest first.
pub(super) fn read_user_layers(
    sources: &Sources,
    paths: &[PathBuf],
    problems: &mut Problems,
) -> Result<Layers, ConfigError> {
    let mut layers = Layers::default();
    for path in paths {
        let shared = Some(path) != sources.user_config.as_ref();
        let read = files::read_layer(path, false);
        // Nobody misses the shared file.
        if shared && matches!(read, Ok(None)) {
            continue;
        }
        let index = problems.note(ConfigScope::User, path, ConfigLayerState::Loaded);
        match problems.keep_layer(index, read)? {
            Some(Some((layer, _))) => {
                let layer = experimental::apply(sources, &layers, layer, path, shared);
                problems.layers[index].ignored_keys = layer.ignored_keys();
                layers.add_user(path, shared, layer.value, &layer.origins);
            }
            Some(None) => problems.layers[index].state = ConfigLayerState::Missing,
            None => {}
        }
    }
    Ok(layers)
}

/// One project file on its way into the layers.
struct ProjectFile {
    /// Where it is noted in the [`Problems`].
    index: usize,
    layer: files::ProjectLayer,
}

/// Read every project file that applies, lowest first.
fn read_project_files(
    sources: &Sources,
    problems: &mut Problems,
) -> Result<Vec<ProjectFile>, ConfigError> {
    let mut found = Vec::new();
    for path in sources.project_files() {
        let read = match &sources.instead {
            Some((instead, text)) if *instead == path => files::project_layer(&path, text),
            _ => files::read_project_layer(&path),
        };
        if matches!(read, Ok(None)) {
            continue;
        }
        let index = problems.note(ConfigScope::Project, &path, ConfigLayerState::Loaded);
        if let Some(Some(layer)) = problems.keep_layer(index, read)? {
            found.push(ProjectFile { index, layer });
        }
    }
    Ok(found)
}

/// Refuse a trusted project file that is not what the review read, or that sets what only
/// the user's config may.
fn check_trusted(trust: &ProjectTrust, layer: &files::ProjectLayer) -> Result<(), ConfigError> {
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
    schema::check_trusted_project(&layer.value, &layer.path, &layer.gated)
}

/// Read every layer, oldest first, merging values and tracking their sources.
///
/// Project plugin/built-in keys are gated by the trust store. Security-owned
/// keys and external plugin fields have already been refused by the schema, so
/// this layer only decides whether the remaining gated keys may load. The review that
/// decides it stays in `sources`, for what is decided next from the same read.
///
/// A read that goes on after a problem leaves out what an untrusted project gates, and
/// never refuses the project for it.
pub(super) fn read_layers(
    sources: &mut Sources,
    problems: &mut Problems,
) -> Result<Layers, ConfigError> {
    let mut layers = read_user_layers(sources, &sources.user_files(), problems)?;
    let mut files = read_project_files(sources, problems)?;
    let mut gated_keys: Vec<Vec<String>> = Vec::new();
    for key in files.iter().flat_map(|file| &file.layer.gated) {
        if !gated_keys.contains(key) {
            gated_keys.push(key.clone());
        }
    }

    let values = layers.sources.iter().map(|layer| &layer.value);
    let mut values = values.chain(files.iter().map(|file| &file.layer.value));
    if values.any(|value| looks_elsewhere(&[], value))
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

    let ignore_all = sources.project_config == ProjectConfigPolicy::IgnoreUntrusted;
    if !files.is_empty() && (ignore_all || !gated_keys.is_empty()) {
        sources.hold_review();
        match problems.keep(sources.review().map_err(trust_error))? {
            Some(review) => {
                let trust = ProjectTrust::from(&*review);
                layers.skipped = hold_back(sources, &trust, gated_keys, &mut files, problems)?;
                if !trust.is_trusted() {
                    for file in &mut files {
                        layers.waiting.extend(hold_gated(&mut file.layer));
                    }
                }
            }
            // Nothing says whether it is trusted.
            None => skip(std::mem::take(&mut files), problems),
        }
    }

    for ProjectFile { index, mut layer } in files {
        let narrowed = narrow_project(&mut layer, &layers);
        if problems.keep_layer(index, narrowed)?.is_none() {
            continue;
        }
        layers.sources.push(files::LayerSource {
            scope: ConfigScope::Project,
            shared: false,
            path: layer.path.clone(),
            value: layer.value.clone(),
            origins: layer.origins.clone(),
        });
        files::merge_origins(
            &mut layers.value,
            layer.value,
            &mut layers.origins,
            &layer.origins,
        );
    }

    // `-c` is the person's own command line, above every file: it is not
    // narrowed as a project is, and it may set user-only keys.
    if sources.overrides.iter().any(|item| !item.key.is_empty()) {
        let source = Path::new(OVERRIDE_SOURCE);
        let index = problems.note(ConfigScope::User, source, ConfigLayerState::Loaded);
        let read = override_layer(&sources.overrides);
        if let Some((layer, _)) = problems.keep_layer(index, read)? {
            let layer = experimental::apply(sources, &layers, layer, source, false);
            problems.layers[index].ignored_keys = layer.ignored_keys();
            // Nearest of all, so a plugin that applies its own precedence between files
            // sees what the command line said as the last word.
            layers.add_user(source, false, layer.value, &layer.origins);
        }
    }
    Ok(layers)
}

/// Decide what `trust` lets in of `files`, whose gated keys are `gated`. Returns what is
/// said of the project when it is not trusted, and leaves the files whose other keys count.
fn hold_back(
    sources: &Sources,
    trust: &ProjectTrust,
    gated: Vec<Vec<String>>,
    files: &mut Vec<ProjectFile>,
    problems: &mut Problems,
) -> Result<Vec<ProjectTrustGate>, ConfigError> {
    let root = trust.root().clone();
    if trust.is_trusted() {
        for file in std::mem::take(files) {
            let checked = check_trusted(trust, &file.layer);
            if problems.keep_layer(file.index, checked)?.is_some() {
                files.push(file);
            }
        }
        return Ok(Vec::new());
    }
    if sources.project_config == ProjectConfigPolicy::IgnoreUntrusted {
        let keys = leaf_paths(files.iter().map(|file| &file.layer.value));
        let gate = ProjectTrustGate::from_paths(root, keys).because(trust.why());
        for file in std::mem::take(files) {
            problems.layers[file.index].state = ConfigLayerState::SkippedUntrusted;
            problems.layers[file.index].skipped_keys = gate.keys().to_vec();
        }
        return Ok(vec![gate]);
    }
    let gate = ProjectTrustGate::from_paths(root, gated).because(trust.why());
    if sources.project_config != ProjectConfigPolicy::SkipUntrusted && !problems.goes_on() {
        return Err(ConfigError::trust_required(gate));
    }
    for file in files {
        problems.layers[file.index].skipped_keys = gated_keys_of(&file.layer);
    }
    Ok(vec![gate])
}

fn gated_keys_of(layer: &files::ProjectLayer) -> Vec<String> {
    layer.gated.iter().map(|key| key.join(".")).collect()
}

/// Note that nothing of `files` applies.
fn skip(files: Vec<ProjectFile>, problems: &mut Problems) {
    for file in files {
        let note = &mut problems.layers[file.index];
        note.state = ConfigLayerState::SkippedUntrusted;
        note.skipped_keys = gated_keys_of(&file.layer);
    }
}

/// Fold what a project file may only tighten into `layer`, over what `below` came to.
fn narrow_project(layer: &mut files::ProjectLayer, below: &Layers) -> Result<(), ConfigError> {
    let (base, path) = (&below.value, layer.path.clone());
    narrow_project_sandbox(&mut layer.value, base, &below.origins, &path)?;
    narrow_project_bash(&mut layer.value, base, &path)?;
    narrow_project_permissions(&layer.value, base, &path)?;
    narrow_project_rows(&mut layer.value, base, &path)
}

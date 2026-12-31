//! What a config layer sets under `experimental`.
//!
//! The block holds the same settings as the root of the file, and each one that this
//! build takes applies as if it were written there. A setting at the root wins over the
//! same one here. What this build does not take is left out and never an error, so that
//! one file serves builds that know different settings.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::{Map, Value};
use servo_agent_sdk::ConfigScope;

use super::error::ConfigError;
use super::files::{self, KeyPath, Origins};
use super::load::{Layers, insert_at};
use super::{LoadedConfig, ProjectConfigPolicy, PromptSetup, Sources, keys, schema};

/// The key of the block.
pub(super) const ROOT: &str = "experimental";

/// The settings of features that are not released, name by name, where `*` is any name.
/// Each works under `experimental` alone, and is refused at the root of a file.
///
/// Add a setting here with the code that reads it, whether core's or a plugin's, and take
/// it out when its feature is released. The published schema leaves these out.
pub(super) const UNRELEASED: &[&[&str]] = &[
    &["app", "bash_verbosity"],
    &["app", "transcript_verbosity"],
    &["app"],
    &["browser", "sites"],
    &["browser"],
    &["plan", "model_starts"],
    &["session_messages"],
    &["session_message_limit"],
];

/// Whether the plugins of a build take the settings that core read from a config.
///
/// Core links no plugin, so what builds the plugin set supplies it
/// ([`Sources::with_plugins_check`]).
pub type PluginsCheck = fn(&PromptSetup, &Sources) -> bool;

/// One layer with its `experimental` block applied.
#[derive(Clone)]
pub(super) struct Applied {
    pub(super) value: Value,
    pub(super) origins: Origins,
    /// The keys under `experimental` that this build does not take.
    pub(super) ignored: Vec<KeyPath>,
}

impl Applied {
    /// The ignored keys as a person writes them.
    pub(super) fn ignored_keys(&self) -> Vec<String> {
        let shown = |key: &KeyPath| format!("{ROOT}.{}", keys::display(key));
        self.ignored.iter().map(shown).collect()
    }
}

/// Apply the `experimental` block of `layer`, which `source` holds, over the `base` of the
/// farther layers. `shared` is as [`Layers::add_user`] takes it.
///
/// The block is taken whole when this build takes all of it, and key by key otherwise. What
/// is asked is the read this layer is for, with the same layers and environment.
pub(super) fn apply(
    sources: &Sources,
    base: &Layers,
    mut layer: Value,
    source: &Path,
    shared: bool,
) -> Applied {
    let block = layer.as_object_mut().and_then(|root| {
        let block = root.remove(ROOT);
        // Taking a key out can move the last one into its place.
        root.sort_keys();
        block
    });
    let mut origins = Origins::new();
    files::collect_origins(&layer, &mut Vec::new(), source, &mut origins);
    let Some(Value::Object(mut block)) = block.filter(|block| *block != Value::Object(Map::new()))
    else {
        return Applied {
            value: layer,
            origins,
            ignored: Vec::new(),
        };
    };

    let mut offer = Offer {
        sources: &Sources {
            project_config: ProjectConfigPolicy::UserOnly,
            overrides: Vec::new(),
            held: None,
            ..sources.clone()
        },
        base,
        root: &layer,
        source,
        shared,
        is_refused: false,
        taken: Value::Object(Map::new()),
        ignored: Vec::new(),
    };
    let nested = block.remove(ROOT).is_some();
    block.sort_keys();
    let block = Value::Object(block);
    remembered(&mut offer, &block);
    if nested {
        offer.ignored.push(vec![ROOT.to_owned()]);
    }

    let Offer { taken, ignored, .. } = offer;
    let label = PathBuf::from(format!("{} ({ROOT})", source.display()));
    let mut taken_origins = Origins::new();
    files::collect_origins(&taken, &mut Vec::new(), &label, &mut taken_origins);
    let mut applied = Applied {
        value: taken,
        origins: taken_origins,
        ignored,
    };
    files::merge_origins(&mut applied.value, layer, &mut applied.origins, &origins);
    applied
}

/// What an [`Offer`] was made of and what it came to.
struct Remembered {
    sources: Sources,
    /// The layers below, lowest first, each with whose it is.
    base: Vec<(ConfigScope, bool, Value)>,
    /// The root of the file, and the block.
    from: [Value; 2],
    taken: Value,
    ignored: Vec<KeyPath>,
}

/// The last answers. A start reads the config many times, and each answer costs a check of
/// every plugin's settings.
static ANSWERS: Mutex<Vec<Remembered>> = Mutex::new(Vec::new());
/// Enough for the user config and `-c`, read for two folders in turn.
const MOST_ANSWERS: usize = 4;

/// Make `offer` of `block`, or take the answer that an equal one had.
fn remembered(offer: &mut Offer<'_>, block: &Value) {
    let base = offer
        .base
        .sources
        .iter()
        .map(|layer| (layer.scope, layer.shared, layer.value.clone()));
    let base: Vec<(ConfigScope, bool, Value)> = base.collect();
    let same = |answer: &Remembered| {
        answer.sources.env == offer.sources.env
            && answer.sources.cwd == offer.sources.cwd
            && answer.sources.plugins_check.map(|check| check as usize)
                == offer.sources.plugins_check.map(|check| check as usize)
            && [&answer.from[0], &answer.from[1]] == [offer.root, block]
            && answer.base == base
    };
    {
        let answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(answer) = answers.iter().find(|answer| same(answer)) {
            offer.taken = answer.taken.clone();
            offer.ignored = answer.ignored.clone();
            return;
        }
    }
    offer.make(block);
    // Neither stays true once the person puts right what is not in these values: a config
    // that is refused without the block, or a theme file.
    let is_passing = offer.is_refused || !offer.ignored.is_empty() && block.get("theme").is_some();
    if is_passing {
        return;
    }
    let mut answers = ANSWERS.lock().unwrap_or_else(PoisonError::into_inner);
    if answers.len() == MOST_ANSWERS {
        answers.remove(0);
    }
    answers.push(Remembered {
        sources: offer.sources.clone(),
        base,
        from: [offer.root.clone(), block.clone()],
        taken: offer.taken.clone(),
        ignored: offer.ignored.clone(),
    });
}

/// The settings of a block as they are tried on this build.
struct Offer<'a> {
    sources: &'a Sources,
    base: &'a Layers,
    root: &'a Value,
    source: &'a Path,
    shared: bool,
    /// Whether the config is refused without the block too.
    is_refused: bool,
    taken: Value,
    ignored: Vec<KeyPath>,
}

impl Offer<'_> {
    fn make(&mut self, block: &Value) {
        if self.take(&[], block) {
            return;
        }
        // Settings that are refused without the block have an error of their own, which
        // the read gives. The block applies then as far as its names and types are right.
        self.is_refused = !self.accepts();
        if !(self.is_refused && self.take(&[], block)) {
            self.each(&[], block);
        }
    }

    /// Whether this build takes the whole config with what was taken so far.
    fn accepts(&self) -> bool {
        let mut candidate = self.taken.clone();
        files::merge(&mut candidate, self.root.clone());
        if schema::check_layer(&candidate, self.source, false).is_err() {
            return false;
        }
        if self.is_refused {
            return true;
        }
        let mut origins = Origins::new();
        files::collect_origins(&candidate, &mut Vec::new(), self.source, &mut origins);
        let mut layers = self.base.clone();
        layers.add_user(self.source, self.shared, candidate, &origins);
        LoadedConfig::from_layers(self.sources.clone(), layers).is_ok_and(|config| {
            self.sources
                .plugins_check
                .is_none_or(|takes| takes(&config.prompt_setup(), self.sources))
        })
    }

    /// Take `value` at `key` if this build accepts it as a whole.
    fn take(&mut self, key: &[String], value: &Value) -> bool {
        let before = self.taken.clone();
        if key.is_empty() {
            self.taken = value.clone();
        } else {
            insert_at(&mut self.taken, key, value.clone());
        }
        let accepted = self.accepts();
        if !accepted {
            self.taken = before;
        }
        accepted
    }

    /// Take what this build accepts of a `value` that it refused as a whole. Returns
    /// whether it took anything.
    fn each(&mut self, key: &[String], value: &Value) -> bool {
        let before = (self.taken.clone(), self.ignored.len());
        let mut any = false;
        for (name, child) in value.as_object().into_iter().flatten() {
            let mut key = key.to_vec();
            key.push(name.clone());
            any |= self.take(&key, child) || self.each(&key, child);
        }
        if !any || self.lost_its_api(key, before.1) {
            self.taken = before.0;
            self.ignored.truncate(before.1);
            self.ignored.push(key.to_vec());
            return false;
        }
        true
    }

    /// Whether `key` is a provider that would now be asked over an API it did not name.
    fn lost_its_api(&self, key: &[String], since: usize) -> bool {
        let provider = key.len() == 2 && key[0] == "providers";
        provider
            && self.ignored[since..].iter().any(|ignored| {
                ignored.len() == 3 && matches!(ignored[2].as_str(), "api" | "preset")
            })
    }
}

/// Where Servo itself writes the setting `key` in the user config: at the root, or under
/// `experimental` while its feature is not released.
#[must_use]
pub fn written_key(key: &str) -> String {
    placed_key(key, UNRELEASED)
}

/// The same for a key that is given name by name, whatever the names in it hold. It can also
/// be below a setting that is not released.
pub(super) fn placed_path(path: &[&str]) -> Vec<String> {
    let is = |pattern: &&&[&str]| {
        let names = pattern.iter().zip(path);
        pattern.len() <= path.len()
            && names
                .into_iter()
                .all(|(want, name)| *want == "*" || want == name)
    };
    let root = UNRELEASED.iter().find(is).map(|_| ROOT);
    let path = root.into_iter().chain(path.iter().copied());
    path.map(str::to_owned).collect()
}

fn placed_key(key: &str, unreleased: &[&[&str]]) -> String {
    match unreleased.iter().any(|path| path.join(".") == key) {
        true => format!("{ROOT}.{key}"),
        false => key.to_owned(),
    }
}

/// Refuse a setting of a feature that is not released at the root of `value`.
pub(super) fn refuse_unreleased(value: &Value, source: &Path) -> Result<(), ConfigError> {
    refuse(value, source, UNRELEASED)
}

fn refuse(value: &Value, source: &Path, unreleased: &[&[&str]]) -> Result<(), ConfigError> {
    let Some(key) = unreleased.iter().find_map(|key| find(value, key)) else {
        return Ok(());
    };
    let key = keys::display(&key);
    Err(ConfigError::file(
        source,
        format!("sets {key}, which is experimental in this build"),
        format!("write it as {ROOT}.{key} in ~/.servo/config.json"),
    ))
}

/// The first place in `value` that `pattern` names.
fn find(value: &Value, pattern: &[&str]) -> Option<KeyPath> {
    let Some((first, rest)) = pattern.split_first() else {
        return Some(Vec::new());
    };
    value
        .as_object()?
        .iter()
        .filter(|(name, _)| *first == "*" || name == first)
        .find_map(|(name, child)| {
            let mut key = vec![name.clone()];
            key.extend(find(child, rest)?);
            Some(key)
        })
}

/// Take the settings of features that are not released out of a config `schema`.
pub(super) fn leave_out_unreleased(schema: &mut Value) {
    leave_out(schema, UNRELEASED);
}

fn leave_out(schema: &mut Value, unreleased: &[&[&str]]) {
    for key in unreleased {
        let Some((last, parents)) = key.split_last() else {
            continue;
        };
        let node = parents.iter().try_fold(&mut *schema, |node, name| {
            if *name == "*" {
                node.get_mut("additionalProperties")
            } else {
                node.get_mut("properties")?.get_mut(name)
            }
        });
        let fields = node.and_then(|node| node.get_mut("properties"));
        if let Some(fields) = fields.and_then(Value::as_object_mut) {
            fields.remove(*last);
        }
    }
}

#[cfg(test)]
mod tests;

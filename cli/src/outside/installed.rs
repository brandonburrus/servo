//! The plugins that the owner installed: which there are, and what each was given.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_core::packages::{LoadedHarness, harnesses, plugin_id};
use servo_agent_core::{PluginSettings, Sources, load_packages_config};
use servo_agent_plugin_sdk::packages::{PackagePiece, PackageValue};
use servo_agent_plugin_sdk::{
    Manifest, Plugin, PluginConfig, PriceTable, Registry, Result, SecretStore,
};

use super::folder::{Folder, Granted};
use super::{Held, Outside, ids_of};
use crate::plugins;
use crate::verbs::Load;

/// What says which are installed, and where the secrets are that they were given.
pub(crate) struct Reading<'a> {
    pub(crate) sources: &'a Sources,
    pub(crate) settings: &'a PluginSettings,
    pub(crate) prices: &'a PriceTable,
}

/// The `api` of each provider that an installed plugin says it has, also where none is started.
pub(crate) fn provider_apis(sources: &Sources) -> Vec<String> {
    let home = sources.servo_home();
    let home = home.and_then(|home| crate::sessions::absolute_home(&home).ok());
    let (Some(home), Ok(config)) = (home, load_packages_config(sources)) else {
        return Vec::new();
    };
    let adds = harnesses(&home, &config).into_iter();
    adds.filter_map(|loaded| loaded.harness.adds)
        .flat_map(|adds| adds.providers)
        .collect()
}

/// The installed plugins of a session and its agents.
#[derive(Default)]
pub(super) struct Installed {
    now: Option<Vec<Made>>,
    /// Those of a reload that is not done yet.
    next: Option<Vec<Made>>,
    /// The id of each that there was.
    ids: BTreeSet<String>,
}

/// One of them, by what it was made from.
#[derive(Clone)]
struct Made {
    root: PathBuf,
    granted: Granted,
    plugin: Arc<dyn Plugin>,
}

impl Installed {
    pub(super) fn add_to(&mut self, all: &mut Vec<Arc<dyn Plugin>>, reading: &Reading<'_>) {
        if self.now.is_none() {
            self.now = Some(self.read(all, reading));
        }
        let now = self.now.iter().flatten();
        all.extend(now.map(|made| Arc::clone(&made.plugin)));
    }

    pub(super) fn again(
        &mut self,
        mut linked: Vec<Arc<dyn Plugin>>,
        reading: &Reading<'_>,
    ) -> Vec<Arc<dyn Plugin>> {
        linked.retain(|plugin| !self.ids.contains(&*plugin.manifest().id));
        let next = self.read(&linked, reading);
        linked.extend(next.iter().map(|made| Arc::clone(&made.plugin)));
        self.next = Some(next);
        linked
    }

    pub(super) fn settle(&mut self) {
        if let Some(next) = self.next.take() {
            self.now = Some(next);
        }
    }

    pub(super) fn granted(&self) -> Vec<String> {
        let all = self.now.iter().chain(&self.next).flatten();
        all.flat_map(|made| made.granted.0.values().cloned())
            .collect()
    }

    /// Those that are installed now and have no name that one of `others` has. What did not
    /// change since is the same plugin as before.
    fn read(&mut self, others: &[Arc<dyn Plugin>], reading: &Reading<'_>) -> Vec<Made> {
        let sources = reading.sources;
        // As for everything else of an Agent Plugin.
        if sources.simple() || sources.agent.is_some() {
            return Vec::new();
        }
        let home = sources.servo_home();
        let home = home.and_then(|home| crate::sessions::absolute_home(&home).ok());
        // Whatever is wrong with the config is said where all of it is read.
        let (Some(home), Ok(config)) = (home, load_packages_config(sources)) else {
            return Vec::new();
        };
        let mut others = ids_of(others);
        let mut secrets = Secrets {
            reading,
            store: None,
        };
        let mut all = Vec::new();
        for loaded in harnesses(&home, &config) {
            // One that the person named with `--plugin` is most likely the same, as they work
            // on it.
            let id = plugin_id(&loaded.name).filter(|id| others.insert(id.clone()));
            let Some(id) = id else { continue };
            self.ids.insert(id.clone());
            let made = match granted(&loaded, sources, &mut secrets) {
                Ok(granted) => self.made(loaded, granted),
                Err(why) => Some(Made {
                    root: loaded.root,
                    granted: Granted::default(),
                    plugin: Arc::new(Unstarted { id, why }),
                }),
            };
            all.extend(made);
        }
        all
    }

    fn made(&self, loaded: LoadedHarness, granted: Granted) -> Option<Made> {
        let root = loaded.root.clone();
        let mut known = self.now.iter().chain(&self.next).flatten();
        if let Some(made) = known.find(|it| it.root == root && it.granted == granted) {
            return Some(made.clone());
        }
        let folder = Folder::installed(loaded, granted.clone())?;
        Some(Made {
            root,
            granted,
            plugin: Arc::new(Outside(Arc::new(Held::of(folder)))),
        })
    }
}

/// The store of the secrets, which is opened once one of them is needed.
struct Secrets<'a> {
    reading: &'a Reading<'a>,
    store: Option<std::result::Result<Arc<dyn SecretStore>, String>>,
}

impl Secrets<'_> {
    fn get(&mut self, name: &str) -> std::result::Result<String, String> {
        let store = self.store.get_or_insert_with(|| {
            let Reading {
                sources,
                settings,
                prices,
            } = self.reading;
            let set = plugins::register(settings, prices, sources, Load::Listing);
            let set = set.map_err(|error| error.to_string())?;
            let none = || "there is no secret store".to_owned();
            set.secret_store().ok_or_else(none)
        });
        let store = store.as_ref().map_err(Clone::clone)?;
        let value = store.get(name).map_err(|error| error.to_string())?;
        let value = value.ok_or_else(|| format!("the secret {name} is not stored"))?;
        Ok(value.expose_secret().to_owned())
    }
}

/// The values of what the owner gave `loaded`.
fn granted(
    loaded: &LoadedHarness,
    sources: &Sources,
    secrets: &mut Secrets<'_>,
) -> std::result::Result<Granted, String> {
    let mut granted = BTreeMap::new();
    for (name, PackageValue(pieces)) in &loaded.env {
        let mut value = String::new();
        for piece in pieces {
            match piece {
                PackagePiece::Text(text) => value.push_str(text),
                PackagePiece::Env(from) => {
                    let found = sources.env.get(from).ok_or_else(|| {
                        format!("the variable {from} is not set in Servo's environment")
                    })?;
                    value.push_str(found);
                }
                PackagePiece::Secret(secret) => value.push_str(&secrets.get(secret)?),
            }
        }
        granted.insert(name.clone(), value);
    }
    Ok(Granted(granted))
}

/// One that lacks something that it was given, in the place of its program.
struct Unstarted {
    id: String,
    why: String,
}

#[async_trait]
impl Plugin for Unstarted {
    fn manifest(&self) -> Manifest {
        let mut manifest = Manifest::new("", "0.0.0", "A plugin that did not start.");
        manifest.id = self.id.clone().into();
        manifest
    }

    async fn register(&self, registry: &mut Registry, _config: &PluginConfig) -> Result<()> {
        registry.warning(
            format!("it was not started, because {}", self.why),
            "give it the value, and run /reload",
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;

//! The model lists endpoints have published, as this machine last read them, and
//! what endpoints rejected when the owner had them probed (ADR-0053).
//!
//! Each endpoint and key source has one file under the servo home, because two keys
//! for one endpoint can be offered different models. The file never holds the key.
//! Reading a list never contacts the endpoint, so an old one stands until the owner
//! does something that asks for another. What a probe found is in a file beside the
//! list, so that asking for a new list keeps it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use servo_agent_sdk::{ListedModel, ReasoningEffort, redacted_url};

use super::files::{self, FileStamp};
use super::{Endpoint, KeySource};
use crate::hash::sha256_hex;

/// How old a list may be before it is worth asking for another.
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// The largest file read back. What is kept of a list is smaller than the list.
const MAX_FILE: u64 = 16 * 1024 * 1024;

/// Which facts a kept list holds. One written with a lower number lacks some, and is stale:
/// 1 added which models are decision models.
const FACTS_VERSION: u64 = 1;

/// What an endpoint said when it was last asked for its models.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelListing {
    listed_at: u64,
    /// Written as `null` for an endpoint that has no list, so that it is not asked
    /// again every time.
    models: Option<Vec<ListedModel>>,
    /// The [`FACTS_VERSION`] of the build that wrote it, or 0 for a file that names none.
    #[serde(default)]
    facts_version: u64,
}

impl ModelListing {
    /// The answer an endpoint gave at `now`.
    #[must_use]
    pub fn new(models: Option<Vec<ListedModel>>, now: SystemTime) -> Self {
        Self {
            listed_at: seconds(now),
            models,
            facts_version: FACTS_VERSION,
        }
    }

    /// When it was asked, in seconds since 1970.
    #[must_use]
    pub fn listed_at(&self) -> u64 {
        self.listed_at
    }

    /// The models the endpoint lists, or `None` when it has no list.
    #[must_use]
    pub fn models(&self) -> Option<&[ListedModel]> {
        self.models.as_deref()
    }

    /// The entry for `model`.
    #[must_use]
    pub fn model(&self, model: &str) -> Option<&ListedModel> {
        self.models()?.iter().find(|listed| listed.id == model)
    }

    /// Whether the list is more than a day old at `now`, or from after it, as a
    /// clock that was set back leaves one, or was kept by a build that read less of it.
    #[must_use]
    pub fn is_stale(&self, now: SystemTime) -> bool {
        let age = seconds(now).checked_sub(self.listed_at);
        self.facts_version < FACTS_VERSION || age.is_none_or(|age| age >= MAX_AGE.as_secs())
    }
}

/// What an endpoint rejected for one model when it was probed. An acceptance is not
/// here, because an endpoint can accept a field and ignore it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Rejections {
    pub(crate) efforts: Vec<ReasoningEffort>,
    /// Request parameters, by the token a config writes.
    pub(crate) params: Vec<String>,
}

/// What an endpoint rejected, by model.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Probes {
    models: BTreeMap<String, Rejections>,
}

fn seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Where the lists are kept. Cloned with the config that holds it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelListings {
    dir: Option<PathBuf>,
}

/// The lists this process has parsed, by file. A session asks for facts on every
/// switch, and a gateway's list is long.
static PARSED: Mutex<BTreeMap<PathBuf, (FileStamp, Arc<ModelListing>)>> =
    Mutex::new(BTreeMap::new());

impl ModelListings {
    /// The lists kept under the servo home `env` names. With no home there are none.
    pub(crate) fn under_home(env: &BTreeMap<String, String>) -> Self {
        Self {
            dir: files::servo_home(env).map(|home| home.join("cache").join("models")),
        }
    }

    /// What `endpoint` last listed. A file that is missing or cannot be read is no
    /// list, never an error.
    #[must_use]
    pub fn read(&self, endpoint: &Endpoint) -> Option<Arc<ModelListing>> {
        let path = self.path(endpoint)?;
        // Stamped before it is read, so a new list in between leaves a stamp that no
        // longer matches.
        let stamp = FileStamp::of(&path)?;
        let mut parsed = PARSED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((held, listing)) = parsed.get(&path)
            && *held == stamp
        {
            return Some(Arc::clone(listing));
        }
        let listing: Arc<ModelListing> = Arc::new(read_json(&path)?);
        parsed.insert(path, (stamp, Arc::clone(&listing)));
        Some(listing)
    }

    /// Keep `listing` as what `endpoint` last listed.
    ///
    /// # Errors
    ///
    /// The I/O error that stopped it; the earlier list is then left as it was.
    pub(crate) fn save(&self, endpoint: &Endpoint, listing: &ModelListing) -> std::io::Result<()> {
        let Some(path) = self.path(endpoint) else {
            return Ok(());
        };
        files::replace_cache(&path, &serde_json::to_vec(listing)?)
    }

    /// What `endpoint` rejected for `model` when it was last probed.
    pub(crate) fn rejections(&self, endpoint: &Endpoint, model: &str) -> Rejections {
        self.probes(endpoint)
            .models
            .remove(model)
            .unwrap_or_default()
    }

    /// Keep `rejections` as what the last probe of `model` found, and leave the
    /// endpoint's other models as they are.
    ///
    /// # Errors
    ///
    /// The I/O error that stopped it; what was found before is then left as it was.
    pub(crate) fn save_rejections(
        &self,
        endpoint: &Endpoint,
        model: &str,
        rejections: Rejections,
    ) -> std::io::Result<()> {
        let Some(path) = self.probe_path(endpoint) else {
            return Ok(());
        };
        let mut probes = self.probes(endpoint);
        probes.models.insert(model.to_owned(), rejections);
        files::replace_cache(&path, &serde_json::to_vec(&probes)?)
    }

    fn probes(&self, endpoint: &Endpoint) -> Probes {
        self.probe_path(endpoint)
            .and_then(|path| read_json(&path))
            .unwrap_or_default()
    }

    fn path(&self, endpoint: &Endpoint) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join(format!("{}.json", name(endpoint))))
    }

    fn probe_path(&self, endpoint: &Endpoint) -> Option<PathBuf> {
        let file = format!("{}.probe.json", name(endpoint));
        Some(self.dir.as_ref()?.join(file))
    }
}

/// The file name for `endpoint`: a digest of what it is and where its key comes
/// from, with every credential a URL can hold taken out first.
fn name(endpoint: &Endpoint) -> String {
    let (kind, key) = match &endpoint.key {
        KeySource::Env(name) => ("env", name.as_str()),
        KeySource::Secret(name) => ("secret", name.as_str()),
        KeySource::Unneeded => ("none", ""),
    };
    let base_url = redacted_url(&endpoint.base_url);
    let identity = [
        endpoint.api.as_str(),
        base_url.trim_end_matches('/'),
        kind,
        key,
    ]
    .join("\n");
    sha256_hex(identity.as_bytes()).to_string()
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

#[cfg(test)]
mod tests;

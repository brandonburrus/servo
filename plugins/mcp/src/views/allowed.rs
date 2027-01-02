//! The sites that the owner lets the views of a server reach, in `mcp/view-sites.json` of Servo's
//! home, where no command can write.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::{Error, Result};

const MOST: u64 = 4 * 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(2);

/// By the digest of a server's entry, so another server of the same name has none.
type Sites = BTreeMap<String, Vec<String>>;

#[derive(Debug)]
pub(super) struct Allowed(pub(super) Option<PathBuf>);

impl Allowed {
    /// Whether the views of the server with this `digest` may reach all of `sites`. A file that
    /// cannot be read allows nothing.
    pub(super) fn has(&self, digest: &str, sites: &[String]) -> bool {
        let all = self.0.as_ref().and_then(|file| {
            let all: Option<Sites> = files::read_json(file, MOST).ok().flatten();
            all
        });
        let given = all.and_then(|mut all| all.remove(digest));
        given.is_some_and(|given| sites.iter().all(|site| given.contains(site)))
    }

    pub(super) fn add(&self, digest: &str, sites: &[String]) -> Result<()> {
        let none = || Error::Invalid("there is no place to keep the answer".to_owned());
        let file = self.0.as_ref().ok_or_else(none)?;
        let cannot = |error| Error::Other(format!("the answer cannot be kept: {error}"));
        files::private_dir(file.parent().ok_or_else(none)?).map_err(cannot)?;
        let _held = files::lock(&file.with_extension("lock"), PATIENCE).map_err(cannot)?;
        let mut all: Sites = files::read_json(file, MOST)
            .map_err(cannot)?
            .unwrap_or_default();
        let given = all.entry(digest.to_owned()).or_default();
        for site in sites {
            if !given.contains(site) {
                given.push(site.clone());
            }
        }
        let text = serde_json::to_vec_pretty(&all).map_err(|it| Error::Other(it.to_string()))?;
        files::replace(file, &text).map_err(cannot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_yes_holds_for_that_server_and_those_sites() {
        let temp = tempfile::tempdir().unwrap();
        let allowed = Allowed(Some(temp.path().join("mcp/view-sites.json")));
        let [a, b] = ["https://a.example", "https://b.example"].map(str::to_owned);
        assert!(!allowed.has("one", std::slice::from_ref(&a)));
        allowed.add("one", std::slice::from_ref(&a)).unwrap();
        assert!(allowed.has("one", std::slice::from_ref(&a)));
        assert!(!allowed.has("one", &[a.clone(), b.clone()]));
        assert!(!allowed.has("two", std::slice::from_ref(&a)));
        allowed.add("one", std::slice::from_ref(&b)).unwrap();
        assert!(allowed.has("one", &[a.clone(), b]));
        std::fs::write(temp.path().join("mcp/view-sites.json"), "[").unwrap();
        assert!(!allowed.has("one", std::slice::from_ref(&a)));
        assert!(allowed.add("one", std::slice::from_ref(&a)).is_err());
        assert!(Allowed(None).add("one", &[a]).is_err());
    }
}

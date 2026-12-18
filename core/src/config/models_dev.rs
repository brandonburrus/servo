//! Context windows read from the models.dev catalog, as a fallback behind config.
//!
//! Only the window is taken from the catalog: its pricing and cache rates are not
//! read here. The catalog is fetched at most once a day into a small cache file,
//! and a session reads the cache, never the network, so a lookup cannot slow or
//! fail a turn. A model the cache does not know has an unknown window.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

/// Where the catalog is fetched from unless `SERVO_MODELS_DEV_URL` says otherwise.
pub const DEFAULT_URL: &str = "https://models.dev/api.json";

/// The environment variable that names another catalog URL; empty turns the fetch
/// off, which is what a test or an offline machine wants.
pub const URL_VARIABLE: &str = "SERVO_MODELS_DEV_URL";

/// How old the cache may be before a session asks for a fresh one.
pub const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// How long one fetch may take, connection and body together.
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// The largest catalog body read. The real one is a little over a megabyte.
const MAX_BODY: usize = 16 * 1024 * 1024;

/// The cache's file name under the servo home.
const CACHE_FILE: &str = "models-dev.json";

/// What the cache knows: each provider's models and their context windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextWindows {
    fetched_at: u64,
    windows: BTreeMap<String, BTreeMap<String, u64>>,
}

impl ContextWindows {
    /// The cache file under `home`.
    #[must_use]
    pub fn cache_path(home: &Path) -> PathBuf {
        home.join("cache").join(CACHE_FILE)
    }

    /// Read the models.dev `api.json` shape: providers by id, each with `models` by
    /// id, each model with `limit.context`. A model without a positive window is
    /// left out.
    ///
    /// # Errors
    ///
    /// A message when `text` is not a JSON object of providers.
    pub fn from_catalog(text: &str, fetched_at: u64) -> Result<Self, String> {
        let catalog: Value =
            serde_json::from_str(text).map_err(|error| format!("not JSON: {error}"))?;
        let providers = catalog
            .as_object()
            .ok_or_else(|| "not an object of providers".to_owned())?;
        let mut windows = BTreeMap::new();
        for (provider, entry) in providers {
            let Some(models) = entry.get("models").and_then(Value::as_object) else {
                continue;
            };
            let known: BTreeMap<String, u64> = models
                .iter()
                .filter_map(|(id, model)| {
                    let window = model.get("limit")?.get("context")?.as_u64()?;
                    (window > 0).then(|| (id.clone(), window))
                })
                .collect();
            if !known.is_empty() {
                windows.insert(provider.clone(), known);
            }
        }
        Ok(Self {
            fetched_at,
            windows,
        })
    }

    /// The cache at `path`; absent or unreadable is an empty cache, never an error.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(Value::Object(cache)) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        let fetched_at = cache.get("fetched_at").and_then(Value::as_u64).unwrap_or(0);
        let windows = cache
            .get("windows")
            .and_then(|windows| serde_json::from_value(windows.clone()).ok())
            .unwrap_or_default();
        Self {
            fetched_at,
            windows,
        }
    }

    /// Write the cache to `path`, replacing any earlier one in one rename.
    ///
    /// # Errors
    ///
    /// The I/O error that stopped it; the old cache is then left as it was.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut cache = Map::new();
        cache.insert("fetched_at".to_owned(), Value::from(self.fetched_at));
        cache.insert(
            "windows".to_owned(),
            serde_json::to_value(&self.windows).unwrap_or_default(),
        );
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, Value::Object(cache).to_string())?;
        std::fs::rename(&temporary, path)
    }

    /// The window of `model` served by the provider named `provider`.
    ///
    /// The provider name is the config's own, so it matches the catalog's id only
    /// when the person named it the same. When it does not, a model id the catalog
    /// lists under providers that all agree on its window still answers; one they
    /// disagree about does not, because a wrong window is worse than none.
    #[must_use]
    pub fn lookup(&self, provider: &str, model: &str) -> Option<u64> {
        if let Some(window) = self
            .windows
            .get(provider)
            .and_then(|models| models.get(model))
        {
            return Some(*window);
        }
        let mut seen = self.windows.values().filter_map(|models| models.get(model));
        let first = *seen.next()?;
        seen.all(|window| *window == first).then_some(first)
    }

    /// Whether a session should ask for a fresh catalog: there is none, or it is
    /// older than `max_age`, or it claims to come from the future.
    #[must_use]
    pub fn is_stale(&self, now: SystemTime, max_age: Duration) -> bool {
        let now = now
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.windows.is_empty()
            || self.fetched_at > now
            || now - self.fetched_at > max_age.as_secs()
    }
}

/// Fetch the catalog from `url` and replace the cache at `path` with its windows.
///
/// Bounded in time and size, and all-or-nothing: any failure leaves the cache as it
/// was, so offline use keeps the last good answer.
///
/// # Errors
///
/// A one-line reason: unreachable, a status other than success, too large, or not
/// a catalog.
pub async fn refresh(url: &str, path: &Path, now: SystemTime) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("could not reach the catalog: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("the catalog answered {}", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_BODY as u64)
    {
        return Err("the catalog is larger than the limit".to_owned());
    }
    let body = response
        .bytes()
        .await
        .map_err(|error| format!("the catalog could not be read: {error}"))?;
    if body.len() > MAX_BODY {
        return Err("the catalog is larger than the limit".to_owned());
    }
    let text = std::str::from_utf8(&body).map_err(|_| "the catalog is not text".to_owned())?;
    let fetched_at = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let catalog = ContextWindows::from_catalog(text, fetched_at)?;
    if catalog.windows.is_empty() {
        return Err("the catalog lists no context windows".to_owned());
    }
    catalog
        .save(path)
        .map_err(|error| format!("the cache could not be written: {error}"))
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    const CATALOG: &str = r#"{
        "openai": {"id": "openai", "models": {
            "gpt-5": {"id": "gpt-5", "limit": {"context": 400000, "output": 128000}},
            "no-limit": {"id": "no-limit"},
            "zero": {"limit": {"context": 0}}
        }},
        "azure": {"models": {"gpt-5": {"limit": {"context": 400000}}, "gpt-4o": {"limit": {"context": 128000}}}},
        "github": {"models": {"gpt-4o": {"limit": {"context": 64000}}}},
        "broken": "not a provider"
    }"#;

    fn windows() -> ContextWindows {
        ContextWindows::from_catalog(CATALOG, 1_000).expect("a catalog")
    }

    #[test]
    fn a_model_is_found_under_the_provider_the_config_names() {
        assert_eq!(windows().lookup("openai", "gpt-5"), Some(400_000));
        assert_eq!(windows().lookup("github", "gpt-4o"), Some(64_000));
    }

    #[test]
    fn a_model_under_another_provider_name_answers_only_when_every_listing_agrees() {
        let windows = windows();
        assert_eq!(
            windows.lookup("work-gateway", "gpt-5"),
            Some(400_000),
            "openai and azure list the same window"
        );
        assert_eq!(
            windows.lookup("work-gateway", "gpt-4o"),
            None,
            "azure and github disagree, so nothing is guessed"
        );
    }

    #[test]
    fn a_model_without_a_positive_window_or_not_listed_is_unknown() {
        let windows = windows();
        assert_eq!(windows.lookup("openai", "no-limit"), None);
        assert_eq!(windows.lookup("openai", "zero"), None);
        assert_eq!(windows.lookup("openai", "not-a-model"), None);
        assert_eq!(ContextWindows::default().lookup("openai", "gpt-5"), None);
    }

    #[test]
    fn a_body_that_is_not_a_catalog_is_refused() {
        assert!(ContextWindows::from_catalog("not json", 1).is_err());
        assert!(ContextWindows::from_catalog("[1, 2]", 1).is_err());
    }

    #[test]
    fn the_cache_round_trips_and_a_missing_or_corrupt_one_is_empty() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());

        assert_eq!(ContextWindows::load(&path), ContextWindows::default());

        windows().save(&path).expect("saved");
        assert_eq!(ContextWindows::load(&path), windows());

        std::fs::write(&path, "{ not json").expect("corrupted");
        assert_eq!(
            ContextWindows::load(&path),
            ContextWindows::default(),
            "an unreadable cache is no cache"
        );
    }

    #[test]
    fn the_cache_is_stale_when_empty_old_or_from_the_future() {
        let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
        let fresh = ContextWindows::from_catalog(CATALOG, 10_000_000 - 60).unwrap();
        assert!(!fresh.is_stale(now, MAX_AGE));

        let old = ContextWindows::from_catalog(CATALOG, 10_000_000 - 90_000).unwrap();
        assert!(old.is_stale(now, MAX_AGE));

        let future = ContextWindows::from_catalog(CATALOG, 10_000_000 + 60).unwrap();
        assert!(future.is_stale(now, MAX_AGE), "a clock that moved back");

        assert!(ContextWindows::default().is_stale(now, MAX_AGE));
    }

    /// Serve one HTTP response on a local port, and say what the request line was.
    async fn serve(status: &'static str, body: String) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let url = format!("http://{}/api.json", listener.local_addr().unwrap());
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await;
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        url
    }

    #[tokio::test]
    async fn a_refresh_replaces_the_cache_with_the_catalogs_windows() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());
        let url = serve("200 OK", CATALOG.to_owned()).await;
        let now = UNIX_EPOCH + Duration::from_secs(5_000);

        refresh(&url, &path, now).await.expect("fetched");

        let cached = ContextWindows::load(&path);
        assert_eq!(cached.lookup("openai", "gpt-5"), Some(400_000));
        assert!(!cached.is_stale(now, MAX_AGE));
    }

    #[tokio::test]
    async fn a_failed_refresh_leaves_the_last_good_cache_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ContextWindows::cache_path(dir.path());
        windows().save(&path).expect("an earlier cache");
        let now = UNIX_EPOCH + Duration::from_secs(5_000);

        let refused = refresh(
            &serve("503 Service Unavailable", String::new()).await,
            &path,
            now,
        )
        .await
        .unwrap_err();
        assert!(refused.contains("503"), "{refused}");

        let garbage = refresh(&serve("200 OK", "<html>".to_owned()).await, &path, now)
            .await
            .unwrap_err();
        assert!(garbage.contains("not JSON"), "{garbage}");

        let empty = refresh(&serve("200 OK", "{}".to_owned()).await, &path, now)
            .await
            .unwrap_err();
        assert!(empty.contains("no context windows"), "{empty}");

        // A port nothing listens on: offline.
        let closed = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            format!("http://{}/api.json", listener.local_addr().unwrap())
        };
        let offline = refresh(&closed, &path, now).await.unwrap_err();
        assert!(offline.contains("could not reach"), "{offline}");

        assert_eq!(
            ContextWindows::load(&path),
            windows(),
            "the cache is as it was"
        );
    }
}
